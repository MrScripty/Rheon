"""Verify one laminar MAC step over a 1 m square step in a 4 x 2 x 1 m duct.

Read one or more wet-cell CSVs. Each file contains one resolution and one
transport scheme. All three schemes have the same first-step reference.
The initial x velocity depends only on y and the other components vanish,
so there is no advective acceleration. The span is periodic and uniform.

This independently solves the discrete first step. Only the initial shear
also has a continuum target here. The calculation does not predict steady
reattachment, later transport or turbulent stresses.
"""

import argparse
import csv
from dataclasses import dataclass
from math import fsum, hypot, isfinite
from pathlib import Path
import sys

HEADER = (
    "n,dt,rho,nu,pressure_x,pressure_y,shear_x,shear_y,"
    "i,j,u_left,u_right,v_bottom,v_top,p"
).split(",")
Field = dict[tuple[int, int], float]


@dataclass
class Snapshot:
    u: Field
    v: Field
    p: Field
    pressure_x: float
    pressure_y: float
    shear_x: float
    shear_y: float


def wet_cells(n):
    for i in range(4 * n):
        for j in range(n if i < n else 0, 2 * n):
            yield i, j


def inlet(n, j):
    q = max(0.0, (j + 0.5) / n - 1.0)
    return 4 * q * (1 - q)


def predictor(n):
    """Return changes in u and v divided by nu*dt/h².

    Only the mixed stress is nonzero. Take its differences in y for u
    and x for v. A bulk corner must have four wet cells. Wall shear is
    integrated separately with a half-cell distance to the static wall.
    """
    nx, ny = 4 * n, 2 * n
    speed = [inlet(n, j) for j in range(ny)]

    def jump(i, j):
        if 0 < i < nx and 0 < j < ny and (i > n or j > n):
            return speed[j] - speed[j - 1]
        return 0.0

    du = {}
    for i in range(nx + 1):
        for j in range(n if i < n else 0, ny):
            if i == 0 or (i == n and j < n):
                du[i, j] = 0.0  # Prescribed inlet and impermeable riser.
                continue
            change = jump(i, j + 1) - jump(i, j)
            if j == ny - 1:
                # Half panel and half mass at the outlet cancel.
                change -= 2 * speed[j]
            if j == n and i <= n:
                # At the lip only half the face width lies over the step.
                change -= (1 if i == n else 2) * speed[j]
            du[i, j] = change

    dv = {}
    for i in range(nx):
        floor = n if i < n else 0
        for j in range(floor, ny + 1):
            dv[i, j] = jump(i + 1, j) - jump(i, j) if floor < j < ny else 0.0
    return du, dv


def pressure(n, rhs):
    """Solve the positive Laplacian at unit spacing by symmetric elimination.

    The step leaves a connected wet graph. Zero gauge pressure half a cell
    beyond the last center adds two to the diagonal there and makes the
    matrix positive definite. X-major indexing bounds the upper bandwidth
    by 2*n, including the change in channel height.
    """
    index = {cell: k for k, cell in enumerate(wet_cells(n))}
    band = []
    values = []
    for (i, j), k in index.items():
        row = [0.0] * (2 * n + 1)
        if i == 4 * n - 1:
            row[0] = 2.0
        for neighbor in ((i - 1, j), (i + 1, j), (i, j - 1), (i, j + 1)):
            if neighbor in index:
                row[0] += 1.0
                offset = index[neighbor] - k
                if offset > 0:
                    row[offset] = -1.0
        band.append(row)
        values.append(rhs[i, j])

    for k, row in enumerate(band):
        if row[0] <= 0:
            raise ArithmeticError("Nonpositive pivot in the reference pressure system")
        width = min(2 * n, len(band) - k - 1)
        for offset in range(1, width + 1):
            if row[offset] == 0:
                continue
            scale = row[offset] / row[0]
            values[k + offset] -= scale * values[k]
            target = band[k + offset]
            for d in range(width - offset + 1):
                target[d] -= scale * row[offset + d]

    for k in reversed(range(len(band))):
        row = band[k]
        width = min(2 * n, len(band) - k - 1)
        tail = fsum(row[d] * values[k + d] for d in range(1, width + 1))
        values[k] = (values[k] - tail) / row[0]
    return dict(zip(index, values, strict=True))


def pressure_force(n, p):
    """Extrapolate linearly to each solid face. Traction is -p times normal."""
    fx = -fsum(1.5 * p[n, j] - 0.5 * p[n + 1, j] for j in range(n)) / n
    fy = -fsum(1.5 * p[i, n] - 0.5 * p[i, n + 1] for i in range(n)) / n
    return fx, fy


def divergence(u, v, i, j):
    return (u[i + 1, j] - u[i, j]) + (v[i, j + 1] - v[i, j])


def reference(n, dt, rho, nu):
    """Apply the pressure correction using phi = h*p/(rho*nu)."""
    du, dv = predictor(n)
    rhs = {cell: -divergence(du, dv, *cell) for cell in wet_cells(n)}
    phi = pressure(n, rhs)
    for (i, j), value in phi.items():
        if (i + 1, j) in phi:
            du[i + 1, j] += value - phi[i + 1, j]
        else:
            du[i + 1, j] += 2 * value
        if (i, j + 1) in phi:
            dv[i, j + 1] += value - phi[i, j + 1]

    if max(abs(divergence(du, dv, *cell)) for cell in phi) > 1e-10:
        raise ArithmeticError("Reference pressure correction left residual divergence")
    ratio = nu * dt * n**2
    u = {(i, j): inlet(n, j) + ratio * change for (i, j), change in du.items()}
    v = {face: ratio * change for face, change in dv.items()}
    p = {cell: rho * nu * n * value for cell, value in phi.items()}
    # Explicit shear samples the initial profile half a cell above the wall.
    shear_x = rho * nu * 2 * n * inlet(n, n)
    return Snapshot(u, v, p, *pressure_force(n, p), shear_x, 0.0)


def read_snapshot(stream):
    rows = csv.reader(stream, strict=True)
    if next(rows, None) != HEADER:
        raise ValueError("Unexpected wet-cell header")
    u, v, p = {}, {}, {}
    metadata = None
    for row in rows:
        if len(row) != len(HEADER):
            raise ValueError(f"Wrong column count at row {rows.line_num}")
        values = tuple(map(float, row))
        if not all(map(isfinite, values)):
            raise ValueError(f"Nonfinite value at row {rows.line_num}")
        if metadata is None:
            n = int(row[0])
            dt, rho, nu = values[1:4]
            if (
                n not in (4, 8, 16, 32)
                or not 0 < dt <= 0.025 / n
                or (rho, nu) != (1.0, 0.01)
            ):
                raise ValueError("Unexpected step fixture parameters")
            expected = wet_cells(n)
            metadata = values[:8]
        elif metadata != values[:8]:
            raise ValueError(f"Inconsistent metadata at row {rows.line_num}")
        i, j = int(row[8]), int(row[9])
        if next(expected, None) != (i, j):
            raise ValueError(f"Unexpected wet cell at row {rows.line_num}")
        left, right, bottom, top, p[i, j] = values[10:]
        if u.setdefault((i, j), left) != left or v.setdefault((i, j), bottom) != bottom:
            raise ValueError(f"Shared face mismatch at row {rows.line_num}")
        u[i + 1, j] = right
        v[i, j + 1] = top
    if metadata is None or next(expected, None) is not None:
        raise ValueError("Incomplete wet-cell table")
    return n, dt, rho, nu, Snapshot(u, v, p, *metadata[4:])


def compare(path):
    with path.open(encoding="utf-8", newline="") as stream:
        n, dt, rho, nu, run = read_snapshot(stream)
    ref = reference(n, dt, rho, nu)
    # Count shared faces once. A large unchanged inlet velocity would mask
    # errors if it were included in the velocity normalization.
    velocity_error = [run.u[f] - ref.u[f] for f in ref.u]
    velocity_error.extend(run.v[f] - ref.v[f] for f in ref.v)
    change = [value - inlet(n, j) for (_, j), value in ref.u.items()]
    change.extend(ref.v.values())
    pressure_error = [run.p[c] - ref.p[c] for c in ref.p]
    # The exact initial profile has du/dy = 4/s over one square metre.
    exact_shear = 4 * rho * nu
    result = dict(
        n=n,
        dt=dt,
        rho=rho,
        nu=nu,
        velocity_max_error_m_s=max(map(abs, velocity_error)),
        velocity_increment_relative_l2=hypot(*velocity_error) / hypot(*change),
        pressure_max_error_pa=max(map(abs, pressure_error)),
        pressure_relative_l2=hypot(*pressure_error) / hypot(*ref.p.values()),
        divergence_max_s_inv=n * max(abs(divergence(run.u, run.v, *c)) for c in ref.p),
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
        continuum_shear_x_n=exact_shear,
        shear_x_bias_pct=100 * (run.shear_x - exact_shear) / exact_shear,
    )
    if not all(map(isfinite, result.values())):
        raise ValueError("Nonfinite comparison result")
    return dict(file=path.name, **result)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("files", type=Path, nargs="+")
    args = parser.parse_args(argv)
    results = []
    for path in args.files:
        try:
            results.append(compare(path))
        except (OSError, ValueError, ArithmeticError, csv.Error) as error:
            parser.error(f"{path}: {error}")
    writer = csv.DictWriter(
        sys.stdout, fieldnames=results[0].keys(), lineterminator="\n"
    )
    writer.writeheader()
    writer.writerows(results)


if __name__ == "__main__":
    main()
