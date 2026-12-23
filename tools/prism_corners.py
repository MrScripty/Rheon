"""Compare diamond-prism pressure, velocity and viscous stencils at the tips.

Run prism_corners.py DRIVER FIELDS.csv HISTORY.csv with the voxel_cut_prism
binary that produced the two files. Supply --work WORK.csv for measured
wall dissipation alongside the estimates from mean velocities.
"""

import argparse
import csv
import json
from pathlib import Path
from statistics import fmean
import subprocess

import cut_prism_history
import prism_corner_flux
import prism_corner_pressure
import prism_corner_work
import prism_field
import prism_pressure
import prism_stage_work
import prism_tip_pressure
import prism_wedge_work


def _window(driver, run, field, data, rows):
    w = field.window
    patches = prism_pressure._probe(driver, run, data[w + "_pa"])
    # The fields file lacks a scheme or backend label. Verify that the
    # pressures reproduce the eight recorded wall sections and the reaction.
    prism_pressure._close(
        patches[:, 8] @ patches[:, 11:],
        [fmean(r[f"p{k}_n"] for r in rows) for k in range(8)],
        "mean wall pressures",
    )
    prism_pressure._close(
        patches[:, 10].sum(),
        fmean(r["applied_pressure_n"] for r in rows),
        "pressure reaction",
    )
    result = prism_corner_pressure.compare(driver, run, field, data, patches=patches)
    inputs = (
        run["shape"],
        run["n"],
        field.case.shift_m,
        field,
        data[w + "_u"],
        data[w + "_v"],
        data["ax"],
        data["ay"],
        patches,
    )
    result["flux"] = prism_corner_flux.compare(*inputs)
    result["mean_velocity_proxies"] = prism_corner_work.compare(*inputs, data["wet"])
    result["interval_means_n"] = {
        k: fmean(row[k] for row in rows)
        for k in ("normal_n", "constrained_shear_n", "dual_blocked_n", "shear_n")
    }
    return result


def compare(driver, fields_path, history_path, fitted, *, work_path=None):
    rows = cut_prism_history.production(history_path)
    run = rows[0]
    if run["shape"] != "diamond":
        raise ValueError("Expected a 45 degree diamond prism")
    case = fitted["ramp"].case
    result = {k: run[k] for k in ("n", "steps", "shift_x_cells", "backend", "scheme")}
    result["reference"] = case._asdict()
    data = prism_pressure._read(fields_path, rows)
    stage = (
        prism_stage_work.compare(work_path, history_path)
        if work_path is not None
        else None
    )
    mid = len(rows) // 2
    for window, section in (("ramp", rows[:mid]), ("hold", rows[mid:])):
        field = fitted[window]
        if field.window != window or field.case != case:
            raise ValueError("Mismatched fitted windows")
        row = _window(driver, run, field, data, section)
        if stage is not None:
            for name, load in row["loads"].items():
                prism_pressure._close(
                    stage[window][name]["pressure_n"],
                    load["solver_n"],
                    name + " pressure",
                )
            row["stage"] = stage[window]
            row["wedge"] = prism_wedge_work.compare(
                work_path, history_path, data, field
            )
            if prism_tip_pressure.supported(run):
                row["tip"] = prism_tip_pressure.compare(run, field, data, row["loads"])
        result[window] = row
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("driver", type=Path)
    parser.add_argument("fields", type=Path)
    parser.add_argument("history", type=Path)
    parser.add_argument("--work", type=Path, help="Measured patch work from this solve")
    parser.add_argument("--cache", type=Path, help="Use saved fitted mean fields")
    parser.add_argument("--divisions", type=int, default=24)
    args = parser.parse_args()
    try:
        run = cut_prism_history.production(args.history)[0]
        if run["shape"] != "diamond":
            raise ValueError("Expected a 45 degree diamond prism")
        if args.cache:
            fitted = prism_field.load(args.cache)
        else:
            steps = run["steps"]
            fitted = prism_field.solve(
                "diamond",
                args.divisions,
                steps * max(1, (512 + steps - 1) // steps),
                shift_m=run["shift_x_cells"] / run["n"],
            )
        result = compare(
            args.driver.resolve(),
            args.fields,
            args.history,
            fitted,
            work_path=args.work,
        )
        print(json.dumps(result, allow_nan=False, indent=2))
    except (
        ArithmeticError,
        OSError,
        ValueError,
        csv.Error,
        subprocess.CalledProcessError,
    ) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
