"""Verify the first laminar interval of voxel_graded_step on a unit-span duct.

Use --grading 0 for uniform spacing or --grading 1 for grading toward the lip.
The initial U varies only in Y. V, W, pressure and k vanish, so the first
interval has no convective acceleration or turbulent viscosity. Periodic Z
is uniform. All integrated fluxes below use the full one-metre span.

This checks a discrete split step, including the pre-projection wall loads.
It does not test later advection, reattachment, or turbulence closure.
"""

import argparse
import csv
from itertools import pairwise
from math import fsum, hypot, isfinite
from pathlib import Path
import sys

from backstep_laminar import Snapshot, read_snapshot, wet_cells


class Grid:
    def __init__(self, n, grading):
        if n not in (4, 8, 16, 32) or grading not in (0, 1):
            raise ValueError("Unexpected step resolution or grading")
        self.n = n
        self.dx = 1 / n
        self.y = []
        for j in range(2 * n + 1):
            r = (j - n) / n
            self.y.append(1 + (r * (0.25 + 0.75 * abs(r)) if grading else r))
        self.h = [b - a for a, b in pairwise(self.y)]
        self.centre = [(a + b) / 2 for a, b in pairwise(self.y)]
        self.speed = [4 * max(y - 1, 0) * (2 - y) for y in self.centre]

    def gap(self, j):
        return self.centre[j] - self.centre[j - 1]


def _solve(rows, rhs):
    """Eliminate a symmetric positive system stored by upper bands.

    Each row starts with its diagonal. The velocity systems have one
    off-diagonal and the wet pressure graph needs at most 2n.
    """
    size = len(rows)
    for i, row in enumerate(rows):
        if not (row[0] > 0 and isfinite(row[0])):
            raise ArithmeticError("Invalid pivot in the reference system")
        end = min(len(row), size - i)
        for d in range(1, end):
            if row[d]:
                multiplier = row[d] / row[0]
                target = rows[i + d]
                rhs[i + d] -= multiplier * rhs[i]
                for k in range(d, end):
                    target[k - d] -= multiplier * row[k]
    for i in reversed(range(size)):
        row = rows[i]
        tail = fsum(row[d] * rhs[i + d] for d in range(1, min(len(row), size - i)))
        rhs[i] = (rhs[i] - tail) / row[0]
        if not isfinite(rhs[i]):
            raise ArithmeticError("Nonfinite reference solution")
    return rhs


def _line(dt, mass, speed, links, forcing):
    """Solve (M + dt K) a = f - K u with zero wall speed at both ends."""
    rows, rhs = [], []
    old = [0.0, *speed, 0.0]
    for j, (m, u, (left, right), force) in enumerate(
        zip(mass, speed, pairwise(links), forcing, strict=True)
    ):
        rows.append([m + dt * (left + right), -dt * right])
        rhs.append(force + left * (old[j] - u) + right * (old[j + 2] - u))
    return _solve(rows, rhs)


def predictor(grid, dt, rho, nu):
    """Solve for both accelerations and the two pre-projection shear loads."""
    n, dx, h = grid.n, grid.dx, grid.h
    nx, ny = 4 * n, 2 * n
    du, dv, stress = {}, {}, {}
    ledge = []
    for i in range(nx + 1):
        # The lower U faces on the riser are fixed. At its lip the
        # horizontal wall covers only the upstream half of one panel.
        floor = n if i <= n else 0
        panel = dx / 2 if i in (0, nx) else dx
        bottom = panel / 2 if i == n else panel
        if i == n:
            for j in range(n):
                du[i, j] = 0.0
        if i == 0:
            for j in range(n, ny):
                du[i, j] = 0.0
        else:
            # Zero tangential traction at the outlet removes the interior
            # XY stresses there. End-wall drag still acts on a half panel.
            links = [2 * nu * bottom / h[floor]]
            links.extend(
                nu * panel / grid.gap(j) if i < nx else 0.0
                for j in range(floor + 1, ny)
            )
            links.append(2 * nu * panel / h[-1])
            acc = _line(
                dt,
                [panel * w for w in h[floor:]],
                grid.speed[floor:],
                links,
                [0.0] * (ny - floor),
            )
            for j, value in enumerate(acc, floor):
                du[i, j] = value

        def u(j):
            return grid.speed[j] + dt * du[i, j]

        if i <= n:
            ledge.append(2 * nu * bottom * u(n) / h[n])
        # The old V vanishes. A mixed strain requires four wet quadrants.
        if 0 < i < nx:
            for j in range(floor + 1, ny):
                stress[i, j] = nu * (u(j) - u(j - 1)) / grid.gap(j)

    riser = []
    for i in range(nx):
        floor = n if i < n else 0
        dv[i, floor] = dv[i, ny] = 0.0
        mass, forcing, drag = [], [], []
        for j in range(floor + 1, ny):
            width = grid.gap(j)
            # The V dual spans adjacent centres. Clip it at the lip to
            # get the actual portion in contact with the vertical wall.
            contact = max(0.0, min(grid.centre[j], 1.0) - grid.centre[j - 1])
            drag.append(2 * nu * contact / dx if i == n else 0.0)
            mass.append(dx * width + dt * drag[-1])
            forcing.append(
                width * (stress.get((i + 1, j), 0.0) - stress.get((i, j), 0.0))
            )
        links = [2 * nu * dx / w for w in h[floor:]]
        acc = _line(dt, mass, [0.0] * len(mass), links, forcing)
        for j, (value, coefficient) in enumerate(
            zip(acc, drag, strict=True), floor + 1
        ):
            dv[i, j] = value
            if coefficient:
                riser.append(coefficient * dt * value)
    return du, dv, rho * fsum(ledge), rho * fsum(riser)


def pressure(grid, rhs):
    """Solve the integrated positive Laplacian over the connected wet graph."""
    n, dx = grid.n, grid.dx
    index = {c: k for k, c in enumerate(wet_cells(n))}
    rows = [[0.0] * (2 * n + 1) for _ in index]

    def add_edge(a, b, weight):
        low, high = index[a], index[b]
        rows[low][0] += weight
        rows[high][0] += weight
        rows[low][high - low] = -weight

    for (i, j), k in index.items():
        if i + 1 < 4 * n:
            add_edge((i, j), (i + 1, j), grid.h[j] / dx)
        else:
            # The outlet fixes pressure at a half-cell distance.
            rows[k][0] += 2 * grid.h[j] / dx
        if j + 1 < 2 * n:
            add_edge((i, j), (i, j + 1), dx / grid.gap(j + 1))
    result = _solve(rows, [rhs[c] for c in index])
    return dict(zip(index, result, strict=True))


def pressure_force(grid, p):
    """Integrate the pressure extrapolated from the nearest two wet centres."""
    n = grid.n
    force_x = -fsum(grid.h[j] * (1.5 * p[n, j] - 0.5 * p[n + 1, j]) for j in range(n))
    weight = (grid.centre[n] - 1) / grid.gap(n + 1)
    force_y = -grid.dx * fsum(
        p[i, n] + weight * (p[i, n] - p[i, n + 1]) for i in range(n)
    )
    return force_x, force_y


def discharge(grid, u, v, i, j):
    return grid.h[j] * (u[i + 1, j] - u[i, j]) + grid.dx * (v[i, j + 1] - v[i, j])


def max_divergence(grid, field):
    return max(
        abs(discharge(grid, field.u, field.v, i, j)) / (grid.dx * grid.h[j])
        for i, j in field.p
    )


def reference(grid, dt, rho, nu):
    # Project the acceleration. The prescribed extruded field is exactly
    # solenoidal, so this avoids differencing close velocities over dt.
    du, dv, sx, sy = predictor(grid, dt, rho, nu)
    rhs = {c: -rho * discharge(grid, du, dv, *c) for c in wet_cells(grid.n)}
    p = pressure(grid, rhs)
    for (i, j), value in p.items():
        neighbour = p.get((i + 1, j), -value)
        du[i + 1, j] += (value - neighbour) / (rho * grid.dx)
        if (i, j + 1) in p:
            dv[i, j + 1] += (value - p[i, j + 1]) / (rho * grid.gap(j + 1))
    u = {(i, j): grid.speed[j] + dt * change for (i, j), change in du.items()}
    v = {face: dt * change for face, change in dv.items()}
    result = Snapshot(u, v, p, *pressure_force(grid, p), sx, sy)
    if max_divergence(grid, result) > 1e-10:
        raise ArithmeticError("Residual divergence in the reference projection")
    return result


def compare(path, grading):
    with path.open(encoding="utf-8", newline="") as stream:
        n, dt, rho, nu, run = read_snapshot(stream)
    grid = Grid(n, grading)
    ref = reference(grid, dt, rho, nu)
    eu = [run.u[k] - u for k, u in ref.u.items()]
    ev = [run.v[k] - v for k, v in ref.v.items()]
    ep = [run.p[k] - p for k, p in ref.p.items()]
    change = [u - grid.speed[j] for (_, j), u in ref.u.items()]
    result = dict(
        n=n,
        grading=grading,
        dt=dt,
        rho=rho,
        nu=nu,
        h_lip_m=grid.h[n],
        u_max_error_m_s=max(map(abs, eu)),
        v_max_error_m_s=max(map(abs, ev)),
        velocity_max_error_m_s=max(map(abs, eu + ev)),
        velocity_increment_relative_l2=hypot(*eu, *ev)
        / hypot(*change, *ref.v.values()),
        pressure_max_error_pa=max(map(abs, ep)),
        pressure_relative_l2=hypot(*ep) / hypot(*ref.p.values()),
        divergence_max_s_inv=max_divergence(grid, run),
        reference_divergence_max_s_inv=max_divergence(grid, ref),
        pressure_x_n=run.pressure_x,
        reference_pressure_x_n=ref.pressure_x,
        pressure_y_n=run.pressure_y,
        reference_pressure_y_n=ref.pressure_y,
        pressure_force_error_n=hypot(
            run.pressure_x - ref.pressure_x, run.pressure_y - ref.pressure_y
        ),
        shear_x_n=run.shear_x,
        reference_shear_x_n=ref.shear_x,
        shear_y_n=run.shear_y,
        reference_shear_y_n=ref.shear_y,
        shear_force_error_n=hypot(run.shear_x - ref.shear_x, run.shear_y - ref.shear_y),
    )
    if not all(map(isfinite, result.values())):
        raise ValueError("Nonfinite comparison result")
    return dict(file=path.name, **result)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--grading", type=int, choices=(0, 1), required=True)
    parser.add_argument("files", type=Path, nargs="+")
    args = parser.parse_args(argv)
    scores = []
    for path in args.files:
        try:
            scores.append(compare(path, args.grading))
        except (ArithmeticError, OSError, ValueError, csv.Error) as exc:
            parser.error(f"{path}: {exc}")
    writer = csv.DictWriter(sys.stdout, fieldnames=list(scores[0]), lineterminator="\n")
    writer.writeheader()
    writer.writerows(scores)


if __name__ == "__main__":
    main()
