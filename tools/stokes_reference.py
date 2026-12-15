"""Independent sparse unsteady Stokes history for a sealed, aligned box.

    OPENBLAS_NUM_THREADS=1 python3 -B tools/stokes_reference.py
    OPENBLAS_NUM_THREADS=1 python3 -B tools/stokes_reference.py --compare CPU.csv GPU.csv

Requires NumPy and SciPy. The solid spans [8/20, 12/20] on each axis of
the unit cube. All walls are stationary and no-slip. At the start of
each interval, evaluate the viscous stress and dissipation on stored
speed v. In component d the acceleration at each face is g_d plus
(step - 2.5) times (y + 0.3 z²), with y and z the next two coordinates
in cyclic order. Report physical speed T v and mean-free pressure at the
end. The pressure solve uses a sparse direct factorization.

Each comparison file must contain both four-step histories. The check
compares scalar norms, total shear components and dissipation for this
discrete problem. It cannot establish local field or physical accuracy.
"""

import argparse
import csv
from dataclasses import dataclass
from pathlib import Path
import sys

import numpy as np
from scipy import sparse
from scipy.sparse.linalg import factorized


N, LOW, HIGH = 20, 8, 12
H, DT, MU, RHO = 1 / N, 0.001, 0.002, 2.0
METHODS = ("mac", "diagonal6")
STEPS = (1, 2, 3, 4)
# Absolute differences in the units of the named columns.
TOLERANCE = {
    "speed_rms_m_s": 2e-13,
    "speed_max_m_s": 2e-13,
    "pressure_rms_pa": 2e-11,
    "shear_x_n": 2e-15,
    "shear_y_n": 2e-15,
    "shear_z_n": 2e-15,
    "dissipation_w": 2e-17,
}
HEADER = ("method", "step", *TOLERANCE)


def rows(indices, coefficients, width):
    """One sparse row per tuple of indices. Negative entries denote fixed faces."""
    cols = np.column_stack(indices)
    weights = np.broadcast_to(coefficients, cols.shape)
    i, j = np.nonzero(cols >= 0)
    return sparse.csr_matrix((weights[i, j], (i, cols[i, j])), shape=(len(cols), width))


@dataclass(frozen=True)
class Operators:
    jump: sparse.csr_matrix
    stiffness: sparse.csr_matrix
    traction: sparse.csr_matrix
    weights: np.ndarray
    drive: np.ndarray
    gravity: np.ndarray


def assemble():
    """Use directed wet-cell connections to number the free face unknowns."""
    wet = np.ones((N, N, N), dtype=bool)
    wet[LOW:HIGH, LOW:HIGH, LOW:HIGH] = False
    cell = np.full_like(wet, -1, dtype=int)
    cell[wet] = np.arange(wet.sum())
    # A face at coordinate q connects the cells at q-e_d and q.
    axes = np.eye(3, dtype=int)
    faces = np.full((3, N + 1, N + 1, N + 1), -1)
    # At unit wall distance the added half volume has zero first
    # moment about the wall. Find its least-norm distribution directly.
    moments = np.vstack((np.ones(6), np.arange(1, 7)))
    extra = np.linalg.lstsq(moments, [0.5, 0.0], rcond=None)[0]
    jumps, weights, drive, gravity, exterior = [], [], [], [], []
    count = 0
    for d, axis in enumerate(axes):
        column = np.moveaxis(wet, d, 0)
        free = column[:-1] & column[1:]
        q = np.argwhere(np.moveaxis(free, 0, d)) + axis
        faces[d][tuple(q.T)] = count + np.arange(len(q))
        count += len(q)
        jumps.append(
            rows([cell[tuple((q - axis).T)], cell[tuple(q.T)]], [-1, 1], wet.sum())
        )
        j, k = (d + 1) % 3, (d + 2) % 3
        y, z = q[:, j], q[:, k]
        drive.append(H * (y + 0.5) + 0.3 * (H * (z + 0.5)) ** 2)
        gravity.append(np.full(len(q), (0.55, -0.215, 0.305)[d]))
        exterior.append(np.isin(q[:, [j, k]], [0, N - 1]).sum(axis=1))
        on_ray = (LOW <= y) & (y < HIGH) & (LOW <= z) & (z < HIGH)
        distance = np.maximum(LOW - q[:, d], q[:, d] - HIGH)
        active = on_ray & (distance > 0) & (distance <= len(extra))
        scale = np.ones(len(q))
        scale[active] += extra[distance[active] - 1]
        weights.append(scale)

    # Normal strains are the three separate directional divergences.
    normal = sparse.block_diag([jump @ jump.T for jump in jumps], format="csr")
    mixed, wall, components = [], [], []
    for d in range(3):
        a, b = (d + 1) % 3, (d + 2) % 3
        # A mixed derivative lives at an edge surrounded by four wet cells.
        corners = np.indices((N - 1, N - 1, N)).reshape(3, -1).T
        q = corners[:, np.argsort([a, b, d])] + axes[a] + axes[b]
        stencil = np.column_stack(
            (
                faces[a][tuple(q.T)],
                faces[a][tuple((q - axes[b]).T)],
                faces[b][tuple(q.T)],
                faces[b][tuple((q - axes[a]).T)],
            )
        )
        complete = stencil[(stencil >= 0).all(axis=1)]
        mixed.append(rows(complete.T, [1, -1, 1, -1], count))
        # Each panel samples the adjacent wet cell's two tangential
        # velocity averages, half a spacing from the solid.
        panel = np.arange(LOW, HIGH)
        q = np.stack(np.meshgrid([LOW - 1, HIGH], panel, panel, indexing="ij"), axis=-1)
        q = q.reshape(-1, 3)[:, np.argsort([d, a, b])]
        for tangent in (a, b):
            lo = faces[tangent][tuple(q.T)]
            hi = faces[tangent][tuple((q + axes[tangent]).T)]
            wall.append(rows([lo, hi], [0.5, 0.5], count))
            components.extend([tangent] * len(q))

    cross = sparse.vstack(mixed)
    sample = sparse.vstack(wall)
    # Two outer half-panels act separately on each tangential face.
    outer = sparse.diags(np.concatenate(exterior))
    stiffness = MU * H * (2 * (normal + sample.T @ sample + outer) + cross.T @ cross)
    total = sparse.csr_matrix(axes[components].T)
    traction = (2 * MU * H) * (total @ sample)
    return Operators(
        sparse.vstack(jumps),
        stiffness,
        traction,
        np.concatenate(weights),
        np.concatenate(drive),
        np.concatenate(gravity),
    )


def history(ops, method):
    if method not in METHODS:
        raise ValueError("Unknown wall method")
    scale = ops.weights if method == "diagonal6" else np.ones_like(ops.weights)
    mass = RHO * H**3 * scale
    net = ops.jump.T @ sparse.diags(scale)
    # Pin the first pressure for the direct solve. Only pressure differences
    # affect the velocity, and the reported RMS removes any common offset.
    solve = factorized((net @ ops.jump)[1:, 1:].tocsc())
    v = np.zeros_like(scale)
    for step in STEPS:
        drag = ops.stiffness @ v
        acceleration = (step - 2.5) * ops.drive + ops.gravity
        predictor = v + DT * (acceleration - drag / mass)
        rhs = RHO * H / DT * (net @ predictor)
        pressure = np.r_[0.0, solve(rhs[1:])]
        corrected = predictor - (DT / (RHO * H)) * (ops.jump @ pressure)
        if not np.isfinite(pressure).all() or not np.isfinite(corrected).all():
            raise ValueError("Nonfinite projected field")
        if np.max(np.abs(net @ corrected)) / H > 1e-11:
            raise ValueError("Nonzero divergence in sparse projection")
        physical = scale * corrected
        pressure -= pressure.mean()
        yield (
            method,
            step,
            np.sqrt(np.mean(physical**2)),
            np.max(np.abs(physical)),
            np.sqrt(np.mean(pressure**2)),
            *(ops.traction @ v),
            v @ drag,
        )
        v = corrected


def compare(stream, expected):
    source = csv.reader(stream, strict=True)
    if tuple(next(source, ())) != HEADER:
        raise ValueError("Invalid Stokes CSV header")
    pending = {(m, str(step)): values for m, step, *values in expected}
    for row in source:
        if len(row) != len(HEADER):
            raise ValueError(f"Line {source.line_num} has the wrong column count")
        key = tuple(row[:2])
        if key not in pending:
            raise ValueError(
                f"Unexpected or duplicate method and step at line {source.line_num}"
            )
        for name, field, want in zip(TOLERANCE, row[2:], pending.pop(key), strict=True):
            try:
                if not field.isascii() or "_" in field or field.strip() != field:
                    raise ValueError
                actual = float(field)
            except ValueError:
                raise ValueError(
                    f"Malformed {name} at line {source.line_num}"
                ) from None
            negative_norm = actual < 0 and not name.startswith("shear_")
            if (
                negative_norm
                or not np.isfinite(actual)
                or abs(actual - want) > TOLERANCE[name]
            ):
                raise ValueError(
                    f"{key[0]} step {key[1]} {name} expected {want}, got {actual}"
                )
    if pending:
        raise ValueError(f"Missing Stokes results {sorted(pending)}")


def main():
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("--compare", type=Path, nargs="+", default=[], metavar="CSV")
    args = parser.parse_args()
    ops = assemble()
    expected = [row for method in METHODS for row in history(ops, method)]
    for path in args.compare:
        try:
            with path.open(encoding="utf-8", newline="") as stream:
                compare(stream, expected)
        except (ValueError, OSError, csv.Error) as error:
            parser.error(f"{path} — {error}")
    output = csv.writer(sys.stdout, lineterminator="\n")
    output.writerow(HEADER)
    output.writerows(expected)


if __name__ == "__main__":
    main()
