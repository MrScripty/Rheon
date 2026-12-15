"""Audit the six unit tangential-acceleration projections against dual bounds."""

import argparse
import csv
import json
import math
from pathlib import Path

from bracket_inertia_audit import compare, refinement, rows, METHODS

DUAL = (
    "divisions,grading,dual_size,dual_wet_cells,normal,depth_m,volume_m3,"
    "lower_n,upper_n,dual_defect_m3,gap_m3"
).split(",")
WALL = (
    "backend,n,normal,depth_m,volume_m3,applied_n,cell_n,linear_n,quadratic_n,"
    "divergence_s_inv,iterations"
).split(",")
AREA = {"x": 0.25 * 0.375, "y": 0.5 * 0.375, "z": 2 * 0.5 * 0.125}
CASES = tuple((axis, h) for h in (1 / 32, 1 / 128) for axis in AREA)


def cases(path, fields):
    data = {}
    for r in rows(path, fields):
        key = r["normal"], r["depth_m"]
        if key not in CASES or key in data:
            raise ValueError("Unexpected or duplicate wall case")
        if not math.isclose(r["volume_m3"], AREA[key[0]] * key[1], rel_tol=1e-10):
            raise ValueError("Incorrect loaded volume")
        data[key] = r
    if len(data) != len(CASES):
        raise ValueError("Expected both depths for each of X, Y and Z")
    return data


def reference(path):
    ref = cases(path, DUAL)
    if len({tuple(r[k] for k in DUAL[:4] + ["gap_m3"]) for r in ref.values()}) != 1:
        raise ValueError("Mixed dual reference meshes")
    for r in ref.values():
        if not (
            r["divisions"].is_integer()
            and 1 <= r["divisions"] <= 48
            and 1 <= r["grading"] <= 3
            and r["dual_size"].is_integer()
            and 1 <= r["dual_size"] <= 12
            and r["dual_wet_cells"].is_integer()
            and r["dual_wet_cells"] > 0
            and 0 <= r["dual_defect_m3"] <= r["volume_m3"] * (1 + 1e-10)
            and r["gap_m3"] >= 0
            and r["lower_n"] <= r["upper_n"]
            and math.isclose(
                r["upper_n"] - r["lower_n"],
                math.sqrt(r["dual_defect_m3"] * r["gap_m3"]),
                rel_tol=1e-10,
                abs_tol=1e-16,
            )
        ):
            raise ValueError("Inconsistent energy interval")
    return ref


def projections(path):
    trials = cases(path, WALL)
    if len({(r["backend"], r["n"]) for r in trials.values()}) != 1:
        raise ValueError("Mixed wall projection settings")
    for r in trials.values():
        if not (
            r["backend"] in ("cpu-mg", "cuda-mg")
            and r["n"].is_integer()
            and 32 <= r["n"] <= 256
            and 0 <= r["divergence_s_inv"] <= 1e-7
            and r["iterations"].is_integer()
            and 1 <= r["iterations"] <= 2000
        ):
            raise ValueError("Invalid wall projection")
    return trials


def analyse(ref, trials, fine=None):
    result = []
    for key in CASES:
        r, t = ref[key], trials[key]
        interval = r["lower_n"], r["upper_n"]
        if interval[0] <= 0:
            raise ValueError("Refine the reference before comparing relative errors")
        row = dict(
            **t, lower_n=interval[0], upper_n=interval[1], errors=compare(t, interval)
        )
        if fine is not None:
            f = fine[key]
            if f["backend"] != t["backend"] or f["n"] <= t["n"]:
                raise ValueError("Use a finer grid on the same backend")
            row.update(
                fine_n=f["n"],
                change={
                    k: refinement(t[k + "_n"], f[k + "_n"], interval) for k in METHODS
                },
            )
        result.append(row)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path)
    parser.add_argument("projection", type=Path)
    parser.add_argument("--compare", type=Path, metavar="FINER")
    args = parser.parse_args()
    try:
        fine = projections(args.compare) if args.compare else None
        result = analyse(reference(args.reference), projections(args.projection), fine)
        print(json.dumps(result, indent=2, allow_nan=False))
    except (OSError, ArithmeticError, ValueError, csv.Error) as e:
        parser.error(str(e))


if __name__ == "__main__":
    main()
