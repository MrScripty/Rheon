"""Independent pressure-inertia interval for the open Rheon bracket.

Run with a fitted grid count per segment, for example
    python3 tools/bracket_inertia.py 4 8 16
Requires NumPy, SciPy and PyAMG. All lengths are in metres. Each row
describes the whole bracket. See docs/implementation/voxel-inlet-inertia.md.
"""

import argparse
import csv
import math
import sys

import numpy as np

PLANES = ((0, 21, 42, 79, 100), (0, 21, 42, 79, 100), (0, 28, 50))
VOLUME = (0.58**2 - 0.37**2) * 0.44


def fitted_grid(n, grading=2.25):
    """Cluster at each bracket plane. Mirror the lower half across z=0.5."""
    if type(n) is not int or n < 1 or not (1 <= grading <= 3):
        raise ValueError("Expected a positive integer and grading in [1,3]")

    def axis(planes):
        t = np.arange(n, dtype=float) / n
        pieces = []
        for i, (a, b) in enumerate(zip(planes, planes[1:])):
            if i == 0:
                position = 1 - (1 - t) ** grading
            elif i == len(planes) - 2:
                position = t**grading
            else:
                u = np.minimum(t, 1 - t)
                v = 0.5 * (2 * u) ** grading
                position = np.where(t <= 0.5, v, 1 - v)
            pieces.append((a + (b - a) * position) / 100)
        return np.concatenate([*pieces, [planes[-1] / 100]])

    edges = tuple(axis(p) for p in PLANES)
    x, y, z = np.ix_(*(np.arange(len(axis) - 1) // n for axis in edges))
    inside = (x >= 1) & (x <= 2) & (y >= 1) & (y <= 2)
    solid = inside & ((x == 1) | (y == 1)) & (z == 1)
    return edges, ~solid


def solve(a, b, *, auxiliary=None):
    """Solve the two independent trial systems. Admissibility is checked separately."""
    from scipy.sparse.linalg import cg, spsolve

    if b.size <= 2500:
        x = spsolve(a, b)
    else:
        from pyamg import ruge_stuben_solver

        hierarchy = ruge_stuben_solver(a if auxiliary is None else auxiliary())
        x, status = cg(a, b, M=hierarchy.aspreconditioner(), rtol=2e-11, maxiter=450)
        if status:
            raise ArithmeticError(f"Trial solver did not converge ({status})")
    defect = np.linalg.norm(a @ x - b) / np.linalg.norm(b)
    if not math.isfinite(defect) or defect > 1e-8:
        raise ArithmeticError(f"Trial solve relative residual {defect}")
    return x


def evaluate(n, grading=2.25, *, enrich=True, on_potential=None, on_flux=None):
    from bracket_inertia_flux import flux
    from bracket_inertia_potential import auxiliary, potential

    edges, fluid = fitted_grid(n, grading)
    improved = {}
    if enrich:
        from bracket_inertia_recovery import recover_flux, recover_potential

    p = potential(
        edges,
        fluid,
        lambda a, b: solve(a, b, auxiliary=lambda: auxiliary(edges, fluid)),
        observer=(
            lambda field: improved.update(
                recover_potential(edges, fluid, field, observe=on_potential)
            )
        )
        if enrich
        else None,
    )
    q = flux(
        edges,
        fluid,
        solve,
        observer=(
            lambda field: improved.update(
                recover_flux(edges, fluid, field, observe=on_flux)
            )
        )
        if enrich
        else None,
    )
    if not all(
        math.isfinite(v) for v in (*p.values(), *q.values(), *improved.values())
    ):
        raise ArithmeticError("Nonfinite reference diagnostic")
    if q["max_imbalance_m2"] > 1e-13 or abs(q["outlet_error_m2"]) > 1e-12:
        raise ArithmeticError("Trial flux is not balanced")
    raw_p, raw_q = 2 * p["lower_m3"], 2 * q["upper_m3"]
    lo = 2 * improved.get("lower_m3", p["lower_m3"])
    hi = 2 * improved.get("upper_m3", q["upper_m3"])
    if not (raw_p - 2e-12 <= lo <= hi <= raw_q + 2e-12 and lo > VOLUME):
        raise ArithmeticError("Inconsistent trial energies")
    return dict(
        divisions=n,
        grading=grading,
        wet_cells=fluid.sum(),
        lower_m3=lo,
        upper_m3=hi,
        width_m3=hi - lo,
        q1_m3=raw_p,
        rt0_m3=raw_q,
        potential_energy_m3=2 * p["energy_m3"],
        potential_inlet_m3=2 * p["inlet_m3"],
        max_imbalance_m2=q["max_imbalance_m2"],
        max_correction_m2=q["max_correction_m2"],
        outlet_error_m2=2 * q["outlet_error_m2"],
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("divisions", type=int, nargs="+")
    parser.add_argument("--grading", type=float, default=2.25)
    parser.add_argument("--basic", action="store_true", help="skip polynomial recovery")
    args = parser.parse_args()
    if len(set(args.divisions)) != len(args.divisions):
        parser.error("Choose distinct division counts")
    if any(n < 1 or n > 48 for n in args.divisions) or not 1 <= args.grading <= 3:
        parser.error("Choose divisions in 1..48 and grading in [1,3]")
    writer = None
    for n in args.divisions:
        row = evaluate(n, args.grading, enrich=not args.basic)
        if not writer:
            writer = csv.DictWriter(
                sys.stdout, fieldnames=list(row), lineterminator="\n"
            )
            writer.writeheader()
        writer.writerow(row)
        sys.stdout.flush()


if __name__ == "__main__":
    main()
