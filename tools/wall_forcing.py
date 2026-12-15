"""Pair split and staged plate measurements at identical spacing and time step.

Use successful Rust test logs. The reference controls are the two cubic
density sweeps and finite_plate_depth_sweep. Stage runs may be separate
logs or combined in one file. Keep pre-kick diagnostics out of the score.
"""

import argparse
import csv
import json
import math
from pathlib import Path
import re

import wall_density as density


FIELDS = ("n", "lateral", "wet", "steps", "depth_m", "wet_average",
          *density.METRICS, "impulse_ns", "end_n", "pre_kick_n",
          "momentum_error_ns", "work_error_j", "loss_j", "damping_j",
          "strip_source_work_j", "strip_reset_work_j", "kick_work_j",
          "explicit_correction_j")
TARGETS = (("impulse_ns", "impulse_rel", density.IMPULSE_NS),
           ("end_n", "end_rel", density.FINAL_N),
           ("pre_kick_n", "pre_kick_rel", density.FINAL_N))
NORMAL = {(24, n, 16, wet, average) for n in (64, 96, 128)
          for wet in (0.16, 0.88, 1.) for average in (False, True)}


def rows(log, tag, fields):
    if ("test result: FAILED" in log or
            not re.search(r"^test result: ok\. [1-9]\d* passed; 0 failed;", log, re.M)):
        raise ValueError("Expected a completed successful plate test")
    records = re.findall(rf"^(?:test \S+ \.\.\. )?{tag} (.+)$", log, re.M)
    if not records:
        raise ValueError(f"Missing {tag} measurements")
    for line in records:
        values = next(csv.reader([line], strict=True))
        if tag == "COMPACT" and values == [
                "depth_m_or_zero" if f == "depth_m" else f for f in fields]:
            continue
        if len(values) != len(fields):
            raise ValueError(f"Incomplete {tag} measurement")
        raw = dict(zip(fields, values))
        average = raw.pop("wet_average")
        if average not in ("true", "false"):
            raise ValueError("Invalid sampling method")
        row = {k: int(v) if k in ("n", "lateral", "steps") else float(v)
               for k, v in raw.items()}
        if not all(map(math.isfinite, row.values())):
            raise ValueError(f"Nonfinite {tag} measurement")
        row["wet_average"] = average == "true"
        row.setdefault("lateral", 16)
        key = tuple(row[k] for k in ("steps", "n", "lateral", "wet", "wet_average"))
        if tag == "COMPACT" and row["depth_m"] != 1/64:
            continue
        if not (row["depth_m"] == 1/64 and row["velocity_l2_rel"] >= 0 and
                0 <= row["momentum_error_ns"] < 1e-13 and
                0 <= row["work_error_j"] < 1e-12 and
                row["loss_j"] > 0 and row["damping_j"] >= 0):
            raise ValueError(f"Invalid depth, velocity or balance at {key}")
        for value, name, target in TARGETS:
            if not math.isclose(row[value]/target - 1, row[name], abs_tol=1e-12, rel_tol=1e-12):
                raise ValueError(f"Incorrect {name} at {key}")
        yield key, row


def controls(density_logs, depth_log):
    reference = {(steps, n, n, 1., False): dict(row, lateral=n, wet_average=False)
                 for (steps, n), row in density.measurements(density_logs).items()}
    for key, row in rows(depth_log, "COMPACT", density.FIELDS):
        if key not in NORMAL or key in reference:
            raise ValueError(f"Unexpected or repeated depth control at {key}")
        reference[key] = row
    if NORMAL.difference(reference):
        raise ValueError("Missing depth controls")
    return reference


def compare(reference, stage_logs):
    pairs, cubic = {}, {}
    for log in stage_logs:
        for key, row in rows(log, "FORCED", FIELDS):
            if key not in reference or key in pairs:
                raise ValueError(f"Unexpected or repeated staged case at {key}")
            baseline = reference[key]
            # Both updates apply the same last MAC increment. Changing the
            # internal split must leave this linear shear response unchanged.
            mismatch = math.fsum([row["end_n"], -row["pre_kick_n"],
                                  -baseline["end_n"], baseline["pre_kick_n"]])
            if abs(mismatch) > 1e-12:
                raise ValueError(f"Changed final source increment at {key}")
            source, reset = row["strip_source_work_j"], row["strip_reset_work_j"]
            if (row["explicit_correction_j"] < 0 or
                    (row["wet"] >= 0.5 and (source == 0 or reset == 0))):
                raise ValueError(f"Invalid work at {key}")
            row["kinetic_change_j"] = math.fsum([
                source, reset, row["kick_work_j"], row["explicit_correction_j"],
                -row["loss_j"], -row["damping_j"]])
            if row["n"] == row["lateral"]:
                cubic[key[:2]] = row
            pairs[key] = dict(split=baseline, staged=row, jump_difference_n=mismatch)
    if reference.keys() != pairs.keys():
        raise ValueError("Missing staged cases")
    ordered = [pairs[k] for k in sorted(pairs)]
    improved = {m: sum(abs(p["staged"][m]) < abs(p["split"][m]) for p in ordered)
                for m in density.METRICS[:3]}
    study = density.compare(cubic)
    return dict(exact_impulse_ns=density.IMPULSE_NS, exact_end_n=density.FINAL_N,
                pairs=ordered, improved=improved, staged_orders=study["spatial"],
                staged_time_change_at_64=study["time_change_at_64"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--density", type=Path, action="append", required=True)
    parser.add_argument("--depth", type=Path, required=True)
    parser.add_argument("stage", type=Path, nargs="+")
    args = parser.parse_args()
    try:
        reference = controls((p.read_text() for p in args.density), args.depth.read_text())
        print(json.dumps(compare(reference, (p.read_text() for p in args.stage)),
                         indent=2, allow_nan=False))
    except (OSError, csv.Error, ValueError, OverflowError) as err:
        parser.error(str(err))


if __name__ == "__main__":
    main()
