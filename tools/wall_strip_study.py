"""Extract the finite-plate study from one successful, serial Rust test run.

See docs/implementation/voxel-wall-strip.md for the exact test filter.
The study needs the plate measurements, pressure work, two startup schedules
and bracket footprint check together. Use wall_strip.py for smaller samples.
"""

import argparse
import csv
import math
from pathlib import Path
import re
from tempfile import TemporaryDirectory

import wall_strip
import wall_strip_depth as depth


def records(log, tag):
    """The test runner can prefix the first stderr line with a test name."""
    return re.findall(r"^(?:test \S+ \.\.\. )?" + tag + r"(.+)$", log, re.MULTILINE)


def write_table(path, rows):
    with path.open("x", newline="", encoding="utf-8") as f:
        writer = csv.DictWriter(f, fieldnames=rows[0], lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)


def check_work(measured, lines):
    rows = list(csv.reader(lines))
    if len(rows) != len(measured)+1 or rows[0] != (
        "case,method,edge,wet,split,steps,pressure_work_j_m2,dissipation_j_m2,"
        "damping_j_m2,explicit_correction_j_m2,kinetic_change_j_m2"
    ).split(","):
        raise ValueError("Missing or incomplete work records")
    for trial, values in zip(measured, rows[1:]):
        key = (values[0], values[1], int(values[2]), float(values[3]),
               int(values[4]), int(values[5])) if len(values) == 11 else None
        if key != tuple(trial[k] for k in wall_strip.HEADER[:6]):
            raise ValueError("Work and shear records must cover the same cases in order")
        work, loss, damping, correction, change = map(float, values[6:])
        residual = abs(change + loss + damping - correction - work)
        if not (loss >= 0 and damping >= 0 and residual < 1e-12):
            raise ValueError(f"Invalid work balance for {key}")
        if (trial["case"] in ("hold", "impulse") and work != 0) or (
                trial["case"] in ("steady", "ramp") and not work > 0):
            raise ValueError(f"Unexpected pressure work for {key}")


def startup(log, controls):
    """Compare depth six using a second tridiagonal solve and exact loss."""
    targets = {(r["wet"], r["steps"]): r for r in controls if r["parents"] == 6}
    rows = []
    for tag, schedule in (("DEPTH", "two_half_steps"), ("GRADED", "cubic")):
        remaining = targets.copy()
        for record in records(log, tag+" "):
            wet, count, mean, end, loss, damping, change = map(float, record.split(","))
            target = remaining.pop((wet, count), None)
            if target is None:
                raise ValueError("Duplicate or unmatched six-parent measurement")
            exact = target["exact_mean_pa"] * wall_strip.IMPULSE_S / math.sqrt(2)
            if not (all(map(math.isfinite, (mean, end, loss, damping, change))) and
                    mean > 0 and end > 0 and loss > 0 and damping >= 0 and change < 0):
                raise ValueError("Invalid six-parent measurement")
            if tag == "DEPTH" and max(abs(mean-target["mean_pa"]), abs(end-target["endpoint_pa"])) > 1e-10:
                raise ValueError("Six-parent result differs from independent calculation")
            rows.append(dict(schedule=schedule, wet=wet, steps=int(count),
                             stages=int(count)+(1 if tag == "DEPTH" else 32),
                             mean_pa=mean, endpoint_pa=end, dissipation_j_m2=loss,
                             damping_j_m2=damping, kinetic_change_j_m2=change,
                             mean_error=mean/target["exact_mean_pa"]-1,
                             endpoint_error=end/target["exact_endpoint_pa"]-1,
                             dissipation_error=loss/exact-1, damping_ratio=damping/exact,
                             kinetic_loss_error=-change/exact-1))
        if remaining:
            raise ValueError(f"Missing {schedule} measurements")
    return rows


def coverage(log):
    lines = records(log, "COVER,")
    if not lines or lines[0] != ("edge,layers,tangent,candidates,conflicts,retained,"
                                 "candidate_m2,conflict_m2,retained_m2,full_m2"):
        raise ValueError("Expected the bracket coverage test")
    pending = {(n, layers, axis) for n in (32, 64, 96, 128)
               for layers in (4, 7) for axis in ("X", "Y", "Z", "ALL")}
    for values in csv.reader(lines[1:]):
        n, layers, tangent, candidates, conflicts, retained, *area = values
        key = int(n), int(layers), tangent
        if key not in pending:
            raise ValueError("Duplicate or unsupported bracket record")
        pending.remove(key)
        counts = tuple(map(int, (candidates, conflicts, retained)))
        if min(counts) < 0 or counts[0] != counts[1] + counts[2] or len(area) != 4:
            raise ValueError("Invalid column counts")
        if not all(abs(c/int(n)**2 - float(a)) < 1e-9 for c, a in zip(counts, area)):
            raise ValueError("Column count and area disagree")
        full = {"X": .9094, "Y": .9094, "Z": 1.0208, "ALL": 2.8396}[tangent]
        if not (abs(full-float(area[3])) < 1e-9 and float(area[0]) <= full):
            raise ValueError("Invalid bracket area")
    if pending:
        raise ValueError("Incomplete bracket coverage study")
    return lines


def build(log, output):
    if "test result: ok." not in log or "test result: FAILED" in log:
        raise ValueError("Expected a successful Rust test run")
    plate = records(log, "STRIP ")
    work = records(log, "WORK ")
    with TemporaryDirectory(dir=output.parent) as folder:
        root = Path(folder)
        path = root / "plate.csv"
        path.write_text("\n".join(plate)+"\n", encoding="utf-8")
        rows = wall_strip.analyse(path)
        clocks = dict(ramp=(12, 24, 48, 96), hold=(12, 24, 48, 96),
                      impulse=(48, 96, 192), steady=(48,))
        expected = {(case, n, wet, split, steps)
                    for case, times in clocks.items() for steps in times
                    for n in (64, 96, 128) for wet in (1/64, .16, .5, .84, .88, 1.)
                    for split in (0, 1, 4, 8, 16, 32) if split or case != "steady"}
        if {(r["case"], r["edge"], r["wet"], r["split"], r["steps"]) for r in rows} != expected:
            raise ValueError("Expected the complete 1278-row plate sweep")
        check_work(rows, work)
        (root / "work.csv").write_text("\n".join(work)+"\n", encoding="utf-8")
        (root / "coverage.csv").write_text("\n".join(coverage(log))+"\n", encoding="utf-8")
        controls = depth.sweep(path)
        write_table(root / "startup.csv", startup(log, controls))
        write_table(root / "depth.csv", controls)
        write_table(root / "analytic.csv", rows)
        (root / "depth.md").write_text(depth.table(controls)+"\n", encoding="utf-8")
        (root / "summary.md").write_text(wall_strip.table(rows)+"\n", encoding="utf-8")
        wall_strip.export_html(rows, root / "index.html")
        output.mkdir()
        for entry in root.iterdir():
            entry.rename(output / entry.name)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=Path)
    parser.add_argument("output", type=Path, help="new report directory")
    args = parser.parse_args()
    try:
        build(args.log.read_text(encoding="utf-8"), args.output)
    except (ValueError, csv.Error, OSError) as error:
        parser.error(str(error))
    print(args.output / "index.html")


if __name__ == "__main__":
    main()
