"""Independent graded, staggered finite volumes for the open bracket.

Density is 1 kg/m³. Axis order is XYZ. Pressure cells and every dual
momentum control volume meet the solid at an actual grid plane. Integrate
the lower half of the duct and reflect at z=0.5 for the default benchmark.
"""

from itertools import combinations

import numpy as np
from scipy.sparse.linalg import cg, splu

from bracket_inertia_flux import _areas, _faces, _grid, _imbalance, _system, _trial


def _pair(field, a, b):
    return np.moveaxis(field, (a, b), (0, 1))


def _sides(field, d):
    face = np.moveaxis(field, d, 0)
    return face[:-1], face[1:]


class Edge:
    """Shear strain and two momentum transports at intersecting grid planes."""

    def __init__(self, widths, fluid, a, b, mu):
        self.a, self.b = a, b
        h = widths[a][:, None, None]
        k = widths[b][None, :, None]
        length = widths[3 - a - b][None, None, :]
        self.dx = (h[:-1] + h[1:]) / 2
        self.dy = (k[:, :-1] + k[:, 1:]) / 2
        wet = _pair(fluid, a, b)
        # Count a quarter cell in the cross derivative when it meets two
        # open faces. On a wall the tangential strain instead spans the
        # half wet cell and the normal velocity is constrained to zero.
        x = wet[1:] & wet[:-1]
        y = wet[:, 1:] & wet[:, :-1]
        dual = 0.0
        for i in (slice(None, -1), slice(1, None)):
            for j in (slice(None, -1), slice(1, None)):
                dual += h[i] * k[:, j] * (x[:, j] & y[i]) / 4
        self.stress = mu * length * dual
        self.ua = h * length / 2
        self.va = k * length / 2

        def walls(solid):
            # Wall area incident on each tangential face sample in the
            # fluid row. Two neighbouring samples split one panel equally.
            wu = mu * h * length * solid / k
            wv = mu * k * length * solid / h
            return wu[:-1] + wu[1:], wv[:, :-1] + wv[:, 1:]

        lower = np.zeros_like(wet)
        upper = np.zeros_like(wet)
        lower[:, :-1] = wet[:, :-1] & ~wet[:, 1:]
        upper[:, 1:] = wet[:, 1:] & ~wet[:, :-1]
        self.wall_u = walls(lower.astype(float) + upper)[0]
        lower.fill(False)
        upper.fill(False)
        lower[:-1] = wet[:-1] & ~wet[1:]
        upper[1:] = wet[1:] & ~wet[:-1]
        self.wall_v = walls(lower.astype(float) + upper)[1]

    def apply(self, velocity, force, transport):
        a, b = self.a, self.b
        x, y = (_pair(velocity[d], a, b) for d in (a, b))
        fx, fy = (_pair(force[d], a, b) for d in (a, b))
        u, v = x[1:-1], y[:, 1:-1]
        strain = np.diff(u, axis=1) / self.dy + np.diff(v, axis=0) / self.dx
        shear = self.stress * strain
        across_y = shear / self.dy
        across_x = shear / self.dx
        if transport:
            # Average the carried component at each dual interface.
            # The transporting flux is the sum of its two half panels.
            vu = v * self.ua
            uv = u * self.va
            across_y -= (vu[1:] + vu[:-1]) * (u[:, 1:] + u[:, :-1]) / 2
            across_x -= (uv[:, 1:] + uv[:, :-1]) * (v[1:] + v[:-1]) / 2
            if a == 0:
                # Zero incoming tangent at the prescribed inlet. The
                # pressure outlet extrapolates it for either flux sign.
                ub = x[-1] * self.va[0]
                fy[-1, 1:-1] -= (ub[1:] + ub[:-1]) * v[-1]
                # The normal velocity at the pressure outlet owns half
                # a dual cell, including its transverse transport.
                transverse = vu[-1] * (x[-1, 1:] + x[-1, :-1]) / 2
                fx[-1, :-1] -= transverse
                fx[-1, 1:] += transverse
        fx[1:-1, :-1] += across_y
        fx[1:-1, 1:] -= across_y
        fy[:-1, 1:-1] += across_x
        fy[1:, 1:-1] -= across_x
        wall = self.wall_u * u
        fx[1:-1] -= wall
        fy[:, 1:-1] -= self.wall_v * v
        return float(wall.sum()) if a == 0 else 0.0


class Projection:
    """One pressure solve per stage. Prescribed inlet, zero traction outlet."""

    def __init__(self, widths, fluid):
        self.h, self.fluid = widths, fluid
        self.matrix, self.source, _ = _system(widths, fluid)
        if self.source.size <= 105000:
            self.direct = splu(self.matrix.tocsc(), permc_spec="MMD_AT_PLUS_A")
        else:
            from pyamg import ruge_stuben_solver

            self.direct = None
            self.preconditioner = ruge_stuben_solver(self.matrix).aspreconditioner()
        self.area = tuple(np.expand_dims(_areas(widths, d), d) for d in range(3))
        self.inertia = self.solve(self.source)
        self.previous = None

    def solve(self, rhs):
        if self.direct is not None:
            p = self.direct.solve(rhs)
        else:
            p, status = cg(
                self.matrix,
                rhs,
                M=self.preconditioner,
                rtol=2e-11,
                maxiter=400,
                x0=getattr(self, "previous", None),
            )
            if status:
                raise ArithmeticError(f"Pressure failed to converge ({status})")
        if not np.isfinite(p).all():
            raise ArithmeticError("Nonfinite pressure")
        return p

    def apply(self, tentative, inlet, dt):
        # Take out the known harmonic inlet solution before solving for
        # the much smaller pressure driven by convection and shear.
        fields = tuple(u * area for u, area in zip(tentative, self.area, strict=True))
        rhs = -_imbalance(fields)[self.fluid] / dt
        rate = (inlet - tentative[0][0, 0, 0]) / dt
        self.previous = self.solve(rhs)
        p = self.previous + rate * self.inertia
        flux = _trial(self.h, self.fluid, p)
        velocity = tuple(
            u + dt * f / area
            for u, f, area in zip(tentative, flux, self.area, strict=True)
        )
        velocity[0][0] = inlet
        pressure = np.zeros_like(self.fluid, dtype=float)
        pressure[self.fluid] = p
        return velocity, pressure


class Flow:
    def __init__(self, edges, fluid, mu=0.001):
        axes, h = _grid(edges, fluid)
        if not fluid[-1].all() or not np.isfinite(mu) or mu < 0:
            raise ValueError("Expected a clear outlet and nonnegative viscosity")
        self.scale = 1 / axes[2][-1]
        self.h, self.fluid, self.mu = h, fluid, mu
        self.volume = h[0][:, None, None] * h[1][None, :, None] * h[2][None, None, :]
        self.projection = Projection(h, fluid)
        self.area = self.projection.area
        self.edges = [Edge(h, fluid, a, b, mu) for a, b in combinations(range(3), 2)]
        self.inverse = _faces(fluid.shape)
        for d in range(3):
            wet = np.moveaxis(fluid, d, 0)
            mass = np.moveaxis(self.volume, d, 0)
            inv = np.moveaxis(self.inverse[d], d, 0)
            inv[1:-1] = (wet[:-1] & wet[1:]) * 2 / (mass[:-1] + mass[1:])
        self.inverse[0][-1] = 2 / self.volume[-1]
        self.rest = _faces(fluid.shape)

    def acceleration(self, velocity, transport=True):
        force = _faces(self.fluid.shape)
        for d in range(3):
            lo, hi = _sides(velocity[d], d)
            left, right = _sides(force[d], d)
            area = _areas(self.h, d)
            stress = 2 * self.mu * (hi - lo) / self.h[d][:, None, None]
            if transport:
                stress -= ((hi + lo) / 2) ** 2
            left += stress * area
            right -= stress * area
        if transport:
            force[0][-1] -= self.area[0][0] * velocity[0][-1] ** 2
        shear = sum(e.apply(velocity, force, transport) for e in self.edges)
        constrained = np.sum(force[0][1:-1][self.inverse[0][1:-1] == 0])
        return (
            tuple(a * m for a, m in zip(force, self.inverse, strict=True)),
            self.scale * shear,
            float(self.scale * constrained),
        )

    def divergence(self, velocity):
        flux = tuple(u * a for u, a in zip(velocity, self.area, strict=True))
        return float(np.max(abs(_imbalance(flux) / self.volume)))

    def momentum(self, velocity):
        u = velocity[0]
        return float(
            self.scale * np.sum(self.fluid * self.volume * (u[:-1] + u[1:]) / 2)
        )

    def pressure_force(self, p, extrapolate=False):
        fluid = self.fluid
        h = self.h[0]
        total = 0.0
        for sign in (1, -1):
            f, q, dx = fluid[::sign], p[::sign], h[::sign]
            panel = f[:-1] & ~f[1:]
            trace = q[:-1]
            if extrapolate:
                trace = trace.copy()
                trace[1:] += (
                    (q[1:-1] - q[:-2])
                    * f[:-2]
                    * (dx[1:-1] / (dx[1:-1] + dx[:-2]))[:, None, None]
                )
            total += sign * np.sum(trace * panel * self.area[0])
        return float(self.scale * total)

    def drag(self, p, velocity, rate):
        # Integral of u_x is the inlet flow times duct length by
        # incompressibility. End sections have unit area and zero net
        # normal viscous traction. Add the prescribed inlet half mass.
        area = self.area[0][0]
        u = velocity[0]
        surface = np.sum((p[0] + u[0] ** 2 - u[-1] ** 2) * area)
        return float(self.scale * surface + (self.h[0][0] / 2 - 1) * rate)

    def step(self, initial, dt, middle, end, *, observe=None):
        """Explicit midpoint on the solenoidal velocity with time-varying inlet."""

        def project(rates, fraction, inlet):
            step = fraction * dt
            trial = tuple(u + step * b for u, b in zip(initial, rates, strict=True))
            return self.projection.apply(trial, inlet, step)

        stage, _ = project(self.acceleration(initial)[0], 0.5, middle)
        rates, shear, constrained = self.acceleration(stage)
        velocity, p = project(rates, 1.0, end)
        rate = (end - initial[0][0, 0, 0]) / dt
        continuum = self.drag(p, stage, rate)
        # The first free dual volume exchanges momentum at x = h/2.
        # The exterior inlet trace in the continuum estimate is at x = 0.
        u = stage[0]
        drag = continuum + self.scale * np.sum(
            (((u[0] + u[1]) / 2) ** 2 - u[0] ** 2) * self.area[0][0]
        )
        pressure = self.pressure_force(p)
        trace = self.pressure_force(p, True)
        if observe is not None:
            observe(u, p)
        return velocity, dict(
            momentum_n=drag,
            inlet_trace_n=continuum,
            constrained_n=constrained,
            closure_n=abs(drag - pressure - shear - constrained),
            cell_pressure_n=pressure,
            pressure_n=trace,
            shear_n=shear,
            drag_n=trace + shear,
            divergence_s_inv=self.divergence(velocity),
            flux_error_m3_s=float(
                np.max(
                    abs(
                        np.sum(velocity[0] * self.area[0], axis=(1, 2)) * self.scale
                        - end
                    )
                )
            ),
            peak_m_s=float(max(np.max(abs(u)) for u in velocity)),
        )
