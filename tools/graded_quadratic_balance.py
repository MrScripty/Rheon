"""Check the instantaneous staggered force and work diagnostic from --growth --stresses.

This checks the spatial operator on each output snapshot. It cannot
check the energy change after a time update with that force applied.
"""

import argparse
import csv
import math
from pathlib import Path
import sys

import graded_backstep_compare as graded
import graded_balance as balance
import graded_transport_compare as transport

HEADER = (
    "step,time,cells,limited_cells,min_scale,free_x_n,free_y_n,free_z_n,"
    "fixed_x_n,fixed_y_n,fixed_z_n,wall_x_n,wall_y_n,wall_z_n,"
    "force_l1_n,free_work_w,fixed_work_w,relief_w,power_l1_w"
)


def audit(row, cells):
    count = row["limited_cells"]
    scale = row["min_scale"]
    relief = row["relief_w"]
    if (
        row["cells"] != cells
        or not 0 <= count <= cells
        or count != int(count)
        or not 0 <= scale <= 1
        or (count == 0) != (scale == 1)
        or relief < 0
        or (not count and relief != 0)
    ):
        raise ValueError("Inconsistent number of fluid cells or realizability limits")

    def residual(terms, scale, target=0.0):
        total = math.fsum(map(abs, terms))
        error = abs(math.fsum([*terms, -target]))
        if total > scale * (1 + 1e-12) or error > scale * 1e-11:
            raise ValueError(f"Force or work does not balance at step {row['step']}")
        return error

    forces = [
        [row[f"{part}_{axis}_n"] for part in ("free", "fixed", "wall")]
        for axis in "xyz"
    ]
    force = row["force_l1_n"]
    if math.fsum(abs(f) for coords in forces for f in coords) > force * (1 + 1e-12):
        raise ValueError("Forces exceed reported L1 magnitude")
    force_error = max(residual(coords, force) for coords in forces)
    work_error = residual(
        [row["free_work_w"], row["fixed_work_w"]], row["power_l1_w"], relief
    )
    return dict(row, max_axis_defect_n=force_error, work_defect_w=work_error)


def history(directory):
    mesh, _, rate = balance.configuration(directory)
    wet = (
        mesh["x_per_h"]
        * mesh["nz"]
        * ((4 + mesh["downstream_h"]) * mesh["ny"] - 4 * mesh["height"])
    )
    with (
        (directory / "quadratic_balance.csv").open(newline="") as source,
        (directory / "budgets.csv").open(newline="") as clock,
    ):
        rows = balance.records(source, HEADER)
        budgets = graded.table(clock, transport.BUDGET)
        previous = 0
        for t in range(1, mesh["samples"] + 1):
            row = next(rows, None)
            if not row or row["time"] != t or row["step"] <= previous:
                raise ValueError("Incorrect force snapshot or step")
            transport.Interval().budget(
                budgets, previous, row["step"], t, mesh["dt_max"], rate
            )
            previous = row["step"]
            yield audit(row, wet)
        if next(rows, None) is not None or next(budgets, None) is not None:
            raise ValueError("Extra force or budget records")


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("run", type=Path)
    args = parser.parse_args()
    try:
        rows = history(args.run)
        first = next(rows)
        writer = csv.DictWriter(sys.stdout, fieldnames=list(first), lineterminator="\n")
        writer.writeheader()
        writer.writerow(first)
        writer.writerows(rows)
    except (ValueError, ArithmeticError, OSError, csv.Error) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
