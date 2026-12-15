"""Separate bracket placement from grid alignment on matched uniform clocks.

For each grid and method supply NAME.viscous.csv files for the unshifted
bracket, both whole-cell translations and at least one fractional translation
on each studied axis. The four companion CSVs use the same NAME. Use --html
for an offline report and --csv for measurements and interpolated controls.
"""

import argparse
from concurrent.futures import ProcessPoolExecutor
import csv
from functools import partial
import io
import json
import math
from pathlib import Path

from bracket_alignment_inputs import read_run

QUANTITIES = ("drag_n", "pressure_n", "shear_n", "upstream_n", "upstream_cell_n",
              "inner_n", "tip_n", "underside_n", "shelf_n", "top_n",
              "negative_cap_n", "positive_cap_n", "caps_n", "normal_n", "reaction_n",
              "dissipation_w", "underside_distance_m", "caps_distance_m")


def controls(samples, axis):
    """Subtract the straight line joining the two adjacent equal-phase positions."""
    if not {-1., 0., 1.}.issubset(samples) or len(samples) < 4:
        raise ValueError(f"Need −1, 0, +1 and at least one fractional shift on {axis.upper()}")
    for offset, actual in sorted(samples.items()):
        lo = math.floor(offset)
        hi = math.ceil(offset)
        fraction = offset - lo
        base = .28 if axis == "z" else .21
        shift = offset/actual["edge"]
        row = dict(actual, axis=axis, shift_m=shift,
                   clearance_low_m=base+shift, clearance_high_m=base-shift)
        for key in QUANTITIES:
            a, b = samples[lo][key], samples[hi][key]
            control = a + fraction*(b-a)
            row["control_"+key] = control
            row["delta_"+key] = actual[key]-control
        if not all(math.isfinite(x) for x in row.values() if isinstance(x, float)):
            raise ValueError("Nonfinite alignment comparison")
        yield row


def read_exports(files, split, jobs):
    # Patch files dominate the workload. Return only the clock and the
    # two window summaries from each process, in input order.
    load = partial(read_run, split=split)
    if jobs == 1:
        yield from map(load, files)
    else:
        with ProcessPoolExecutor(max_workers=jobs) as pool:
            yield from pool.map(load, files)


def compare(files, split, jobs=1):
    if not files or not math.isfinite(split) or split <= 0:
        raise ValueError("Supply viscous work files and a positive split time")
    if type(jobs) is not int or not 1 <= jobs <= 8:
        raise ValueError("Use from 1 to 8 concurrent readers")
    runs = {}
    clock = None
    for filename, (protocol, windows) in zip(files, read_exports(files, split, jobs), strict=True):
        if clock is None:
            clock = protocol
        if clock != protocol:
            raise ValueError("Use matching accepted clocks, inlet speeds and ramp histories")
        for run in windows:
            group = runs.setdefault((run["edge"], run["wall"], run["window"]), {})
            key = run["axis"], run["offset"]
            if key in group:
                raise ValueError(f"Duplicate bracket position in {filename}")
            group[key] = run
    rows = []
    for (edge, method, _), group in sorted(runs.items()):
        axes = sorted({axis for axis, _ in group if axis})
        if not axes or ("", 0.) not in group:
            raise ValueError(f"Need an unshifted reference and translated {method} runs at {edge}³")
        for axis in axes:
            samples = {x: v for (a, x), v in group.items() if not a or a == axis}
            rows.extend(controls(samples, axis))
    return rows


def summary(rows):
    lines = ["# Bracket alignment", "",
             "Largest absolute departure from the adjacent whole-cell controls. "
             "Each row shows signed changes at that shift, in mN or mW. "
             "Clearance can also have a nonlinear effect.", "",
             "| Grid | Wall | Window | Axis | Shift (cells) | Drag | Pressure | Shear "
             "| Reaction | Dissipation |", "|---|---|---|---|---:|---:|---:|---:|---:|---:|"]
    groups = {}
    for r in rows:
        if not float(r["offset"]).is_integer():
            groups.setdefault((r["edge"], r["wall"], r["window"], r["axis"]), []).append(r)
    for (edge, wall, window, axis), samples in groups.items():
        peak = max(samples, key=lambda r: abs(r["delta_drag_n"]))
        changes = [peak["delta_"+key] for key in
                   ("drag_n", "pressure_n", "shear_n", "reaction_n", "dissipation_w")]
        lines.append(f"| {edge}³ | {wall} | {window} | {axis.upper()} | {peak['offset']:+g} | "
                     + " | ".join(f"{1000*x:+.5f}" for x in changes) + " |")
    return "\n".join(lines)


def study(files, split, as_csv=False, html=None, jobs=1):
    rows = compare(files, split, jobs)
    if html is not None:
        template = Path(__file__).with_suffix(".html").read_text(encoding="utf-8")
        marker = "__ALIGNMENT_DATA__"
        if template.count(marker) != 1:
            raise ValueError("Missing or ambiguous alignment data marker")
        data = json.dumps(rows, allow_nan=False, separators=(",", ":")).replace("<", r"\u003c")
        with Path(html).open("x", encoding="utf-8") as out:
            out.write(template.replace(marker, data))
    if as_csv:
        output = io.StringIO()
        writer = csv.DictWriter(output, fieldnames=rows[0], lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)
        return output.getvalue().rstrip("\n")
    return summary(rows)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("files", nargs="+", type=Path, metavar="NAME.viscous.csv")
    parser.add_argument("--split-s", required=True, type=float)
    parser.add_argument("--csv", action="store_true")
    parser.add_argument("--html", type=Path)
    parser.add_argument("--jobs", type=int, default=1, help="Concurrent CSV readers (1 to 8)")
    args = parser.parse_args()
    try:
        print(study(args.files, args.split_s, args.csv, args.html, args.jobs))
    except (OSError, ValueError, TypeError, KeyError, OverflowError, csv.Error) as err:
        parser.error(str(err))


if __name__ == "__main__":
    main()
