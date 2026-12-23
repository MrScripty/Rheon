"""Fitted Taylor–Hood operators for the lower half of the square-prism duct.

Each rectangle has continuous biquadratic velocity and bilinear pressure.
Velocity vectors contain all X entries followed by all Y entries. Operators
include the Dirichlet rows so the time integrator can recover reactions.
All integrals use a one-metre span and exclude the reflected upper half.
"""

import numpy as np
from scipy.sparse import bmat, csr_matrix, hstack


def _axis(values, end):
    a = np.asarray(values, dtype=float)
    if (
        a.ndim != 1
        or len(a) < 2
        or not np.isfinite(a).all()
        or not np.all(np.diff(a) > 0)
    ):
        raise ValueError("Expected finite strictly increasing mesh coordinates")
    if a[0] != 0 or a[-1] != end:
        raise ValueError("Expected the lower half of the 2 m by 1 m duct")
    return a


def _nodes(x, y, i, j, degree):
    def axis(a):
        if degree == 1:
            return a
        b = np.empty(2 * len(a) - 1)
        b[::2] = a
        b[1::2] = 0.5 * (a[:-1] + a[1:])
        if np.any(np.diff(b) <= 0):
            raise ValueError("Mesh cannot resolve distinct Q2 midpoint nodes")
        return b

    xx, yy = axis(x), axis(y)
    offset = np.arange(degree + 1)
    local = (offset[:, None] * len(xx) + offset).ravel()
    ids = (degree * (j * len(xx) + i))[:, None] + local
    # Compact after deleting solid cells so no unused basis function survives.
    active, indices = np.unique(ids, return_inverse=True)
    rows, cols = np.divmod(active, len(xx))
    return np.column_stack((xx[cols], yy[rows])), indices.reshape(ids.shape)


def _basis():
    # With one differentiated Q2 factor and two undifferentiated Q2 factors,
    # convection has degree five along that axis and six across it.
    t, weights = np.polynomial.legendre.leggauss(4)
    t, weights = (t + 1) / 2, weights / 2
    p = np.column_stack((1 - t, t))
    v = np.column_stack(((1 - t) * (1 - 2 * t), 4 * t * (1 - t), t * (2 * t - 1)))
    d = np.column_stack((4 * t - 3, 4 - 8 * t, 4 * t - 1))
    return (
        np.kron(weights, weights),
        np.kron(p, p),
        np.kron(v, v),
        np.kron(v, d),
        np.kron(d, v),
    )


def _assemble(rows, cols, local):
    shape = len(rows), rows.shape[1], cols.shape[1]
    i = np.broadcast_to(rows[:, :, None], shape)
    j = np.broadcast_to(cols[:, None, :], shape)
    return csr_matrix((local.ravel(), (i.ravel(), j.ravel())))


def _integral(ids, weights, size):
    return np.bincount(ids.ravel(), weights.ravel(), minlength=size)


class Model:
    """Assemble on fitted edge coordinates in metres, optionally without the prism.

    The inlet prescribes X only. Both horizontal duct boundaries constrain Y.
    The solid constrains both components and the outlet has natural traction.
    `inlet` and `solid` select X rows only, `constrained` includes both components.
    """

    def __init__(self, x, y, mu=0.01, *, shift_x=0.0, obstacle=True):
        x, y = _axis(x, 2), _axis(y, 0.5)
        if not np.isfinite(mu) or mu < 0:
            raise ValueError("Expected finite nonnegative dynamic viscosity")
        left, right, bottom = 0.625 + shift_x, 0.875 + shift_x, 0.375
        fluid = np.ones((len(y) - 1, len(x) - 1), dtype=bool)
        if obstacle:
            if left not in x[1:-1] or right not in x[1:-1] or bottom not in y[1:-1]:
                raise ValueError("Mesh must contain all three interior prism planes")
            fluid[(y[:-1, None] >= bottom) & (x[:-1] >= left) & (x[:-1] < right)] = (
                False
            )
        j, i = np.nonzero(fluid)
        self.velocity_xy, v = _nodes(x, y, i, j, 2)
        self.pressure_xy, p = _nodes(x, y, i, j, 1)
        m = len(self.velocity_xy)
        xx, yy = self.velocity_xy.T
        self.inlet = np.flatnonzero(xx == 0)
        wall = obstacle & (xx >= left) & (xx <= right) & (yy >= bottom)
        self.solid = np.flatnonzero(wall)
        fixed_y = m + np.flatnonzero(wall | (yy == 0) | (yy == 0.5))
        self.constrained = np.r_[self.inlet, self.solid, fixed_y]
        self._cells = v
        self._hx, self._hy = np.diff(x)[i, None], np.diff(y)[j, None]
        self._operators(v, p, mu)
        self._traces(v, p, x, y, i, j, (left, right, bottom), mu, obstacle)

    def _operators(self, v, p, mu):
        hx, hy = self._hx, self._hy
        w, q, basis, dx, dy = _basis()
        self._quadrature = w, basis, dx, dy

        def terms(scale, test, trial):
            return scale[:, :, None] * ((test.T * w) @ trial)

        self.mass = _assemble(v, v, terms(hx * hy, basis, basis))
        # Each block integrates 2 mu times the double contraction of strains.
        xx = _assemble(v, v, terms(mu * hy / hx, dx, dx))
        yy = _assemble(v, v, terms(mu * hx / hy, dy, dy))
        xy = _assemble(v, v, terms(np.full_like(hx, mu), dy, dx))
        self.stiffness = bmat([[2 * xx + yy, xy], [xy.T, xx + 2 * yy]], format="csr")
        self.divergence = hstack(
            [
                _assemble(p, v, terms(hy, q, dx)),
                _assemble(p, v, terms(hx, q, dy)),
            ],
            format="csr",
        )

    def _traces(self, v, p, x, y, i, j, planes, mu, obstacle):
        m = len(self.velocity_xy)
        # Consistent Q2 mass on each inlet edge. Its normal speed is
        # uniform. The reservoir carries no tangential momentum.
        inlet = i == 0
        self._inlet_edges = v[inlet, ::3] + m
        self._inlet_height = self._hy[inlet]
        outlet = i == len(x) - 2
        simpson = np.array([1.0, 4.0, 1.0]) / 6
        self._outlet = _integral(v[outlet, 2::3], self._hy[outlet] * simpson, m)
        self._pressure = np.zeros(len(self.pressure_xy))
        self._shear = np.zeros(2 * m)
        if not obstacle:
            return
        left, right, bottom = planes
        # Fluid pressure pushes right on the leading face and left on the rear.
        for side, edge, sign in [(x[i + 1] == left, 1, 1), (x[i] == right, 0, -1)]:
            mask = side & (y[j] >= bottom)
            nodes = p[mask, edge::2]
            weights = np.broadcast_to(sign * self._hy[mask] / 2, nodes.shape)
            self._pressure += _integral(nodes, weights, len(self._pressure))

        # The only horizontal face has outward solid normal -Y. Integrate
        # -mu (d_y u + d_x v) on its wet side, including the trace derivative.
        under = (x[i] >= left) & (x[i] < right) & (y[j + 1] == bottom)
        slope = np.kron([1.0, -4.0, 3.0], simpson)
        weights = -mu * self._hx[under] / self._hy[under] * slope
        self._shear[:m] = _integral(v[under], weights, m)
        ends = v[under][:, [6, 8]]
        self._shear[m:] = _integral(ends, np.broadcast_to([mu, -mu], ends.shape), m)

    def convection(self, velocity):
        """Return the load ∫ test · (velocity · ∇) velocity."""
        m = len(self.velocity_xy)
        w, basis, dx, dy = self._quadrature
        u = velocity[:m][self._cells]
        v = velocity[m:][self._cells]
        tx = (u @ basis.T) * (w * self._hy)
        ty = (v @ basis.T) * (w * self._hx)

        def component(values):
            # Subtract a local constant before differentiating on graded cells.
            delta = values - values[:, 4:5]
            term = tx * (delta @ dx.T) + ty * (delta @ dy.T)
            return _integral(self._cells, term @ basis, m)

        return np.concatenate((component(u), component(v)))

    def surface(self, velocity, pressure):
        """Return pressure and tangential shear forces on the solid along X in N."""
        return float(self._pressure @ (pressure - pressure[0])), float(
            self._shear @ velocity
        )

    def reservoir_convection(self, velocity):
        """Replace the incoming tangential flux of the interior trace by zero."""
        result = self.convection(velocity)
        normal = velocity[self.inlet]
        if not np.all(normal == normal[0]):
            raise ValueError("The inlet requires uniform X velocity")
        edge = self._inlet_edges
        mass = np.array([[4.0, 2.0, -1.0], [2.0, 16.0, 2.0], [-1.0, 2.0, 4.0]]) / 30
        # n = -X. The boundary correction is (-U)(0 - v_y).
        values = normal[0] * self._inlet_height * (velocity[edge] @ mass)
        np.add.at(result, edge, values)
        return result

    def outlet_flux(self, velocity):
        """Outward volume flux across the outlet in m³/s."""
        return float(self._outlet @ velocity[: len(self._outlet)])
