"""Check one Rust wall-strip sweep against analytical plate solutions.

The benchmark fixes the fluid, outer speed, pressure gradient and duration
for each case. Use the Rust benchmark's CSV with the same physical settings.
Each row represents one measured window. Sparse sweeps are supported.
"""

import argparse
import csv
from collections import defaultdict
import json
import math
from pathlib import Path
import sys


HEADER = ("case", "method", "edge", "wet", "split", "steps", "mean_pa", "endpoint_pa",
          "bulk_m_s", "momentum_error_pa_s", "energy_error_j_m2")
METRICS = (("mean", "pa"), ("endpoint", "pa"), ("bulk", "m_s"))
RAMP_S = .006
IMPULSE_S = .0125
CASES = ("ramp", "hold", "impulse", "steady")


def reference(case, height):
    """Mean stress, endpoint stress and bulk velocity in SI units.

    For an impulsive start, τ(t) = U √(ρ μ / (π t)). Integrate before
    evaluating the singular first interval. For a smooth start, superpose
    increments of speed using the same integrated kernel. At t = r R the
    impulse divided by R is U √(ρ μ / (π R)) times
    12 ∫₀¹ q (1-q) √(r-q) dq for r = 1, 2. Subtract the two cumulative
    results for the second window. Both problems use a half-space since
    the nearest symmetry plane is over 39 √(ν t) from the wall.
    """
    if case == "steady":
        # μ u'' = −G, u(0) = 0 and u'(H) = 0 give u = G y(2H-y)/(2μ).
        gradient, mu = .2, .02
        shear = gradient * height
        return shear, shear, shear * height / (3*mu)
    if case == "impulse":
        speed, rho, mu = 1., 2., .02
        end = speed * math.sqrt(rho * mu / (math.pi * IMPULSE_S))
        return 2*end, end, None
    if case not in ("ramp", "hold"):
        raise ValueError("Unknown wall-strip case")
    speed, rho, mu = .1, 1., .001
    scale = speed * math.sqrt(rho * mu / (math.pi * RAMP_S))
    factor = 48/35 if case == "ramp" else 64*(2-math.sqrt(2))/35
    return scale * factor, None, None


def measurement(fields):
    if len(fields) != len(HEADER):
        raise ValueError("Expected one complete wall-strip row")
    row = dict(zip(HEADER, fields))
    case, method = row["case"], row["method"]
    if case not in CASES or method not in ("planar", "strip"):
        raise ValueError("Unknown case or wall method")
    for key in HEADER[2:]:
        if key in ("edge", "split", "steps"):
            row[key] = int(row[key])
            if not 0 <= row[key] < 2**53:
                raise ValueError(f"Expected an exactly representable nonnegative integer for {key}")
        else:
            row[key] = float(row[key])
            if not math.isfinite(row[key]):
                raise ValueError(f"Non-finite {key}")
    n, wet, split, steps = (row[k] for k in ("edge", "wet", "split", "steps"))
    if n < 16 or n % 2 or not 0 < wet <= 1:
        raise ValueError("Expected an even edge of at least 16 and a wet fraction in (0,1]")
    if (method == "planar" and split != 0) or (method == "strip" and not 1 <= split <= 32):
        raise ValueError("Expected split 0 for planar or 1 to 32 for strip")
    if not steps or (case in ("ramp", "hold") and steps % 2):
        raise ValueError("Expected positive steps, even for the two ramp windows")
    if min(row["momentum_error_pa_s"], row["energy_error_j_m2"]) < 0:
        raise ValueError("Expected nonnegative absolute balance residuals")
    row["height_m"] = (n//2 - 1 + wet) / n
    duration = IMPULSE_S if case == "impulse" else 2*RAMP_S
    row["dt_s"] = None if case == "steady" else duration/steps
    for (metric, unit), target in zip(METRICS, reference(case, row["height_m"])):
        key = f"{metric}_{unit}"
        error = None if target is None else (row[key] - target)/target
        # Leave room for a difference between two errors in percent.
        if error is not None and not math.isfinite(200*error):
            raise ValueError(f"Non-finite relative error for {key}")
        row[f"exact_{key}"] = target
        row[f"{metric}_error"] = error
    return row


def group(rows, *keys):
    grouped = defaultdict(list)
    for row in rows:
        grouped[tuple(row[k] for k in keys)].append(row)
    return grouped


SWEEP = ("case", "method", "edge", "split", "steps")


def analyse(path):
    """Return numeric rows. Errors are signed fractions, missing comparisons are None."""
    index = {}
    with Path(path).open(encoding="utf-8", newline="") as stream:
        reader = csv.reader(stream, strict=True)
        if tuple(next(reader, ())) != HEADER:
            raise ValueError(f"{path} needs the Rust wall-strip CSV header")
        for fields in reader:
            try:
                row = measurement(fields)
                key = tuple(row[k] for k in (*SWEEP, "wet"))
                if key in index:
                    raise ValueError("Duplicate case, method, edge, split, steps and wet fraction")
                index[key] = row
            except ValueError as error:
                raise ValueError(f"{path} line {reader.line_num} — {error}") from error
    if not index:
        raise ValueError(f"{path} has no measurements")
    rows = list(index.values())
    for (case, method, edge, _, wet), series in group(rows, *SWEEP[:-1], "wet").items():
        previous = None
        for row in sorted(series, key=lambda r: r["steps"]):
            steps = row["steps"]
            planar = index.get((case, "planar", edge, 0, steps, wet)) if method == "strip" else None
            row["previous_steps"] = previous["steps"] if previous else None
            for metric, _ in METRICS:
                key = f"{metric}_error"
                change = None
                if previous and row[key] is not None:
                    change = row[key] - previous[key]
                row[f"{metric}_step_change"] = change
                row[f"planar_{key}"] = planar[key] if planar else None
            if case != "steady":
                previous = row
    for sweep in group(rows, *SWEEP).values():
        for row in sweep:
            row["alignment_count"] = len(sweep)
        for metric, _ in METRICS:
            key = f"{metric}_error"
            values = [r[key] for r in sweep]
            span = None if len(values) < 2 or values[0] is None else max(values)-min(values)
            for row in sweep:
                row[f"{key}_span"] = span
    return rows


def table(rows):
    """Summarize each sweep without pairing different alignments or clocks."""
    def interval(values, fmt):
        low, high = min(values), max(values)
        return format(low, fmt) if low == high else f"{low:{fmt}} to {high:{fmt}}"

    momentum = max(r["momentum_error_pa_s"] for r in rows)
    energy = max(r["energy_error_j_m2"] for r in rows)
    lines = ["## Wall-strip benchmark", "",
             f"Maximum absolute residuals are {momentum:.4g} Pa·s in momentum and "
             f"{energy:.4g} J/m² in energy. Δt is nominal. For an impulsive start the "
             "strip takes two half steps over the first interval. Steady runs check equilibrium.",
             "Errors are signed percentages relative to the analytical solution. "
             "Span and maximum absolute change from the preceding coarser timestep "
             "are in percentage points. Parentheses give the number of paired offsets. "
             "The last column compares worst absolute errors on the same offsets and clocks."]
    sweeps = group(rows, *SWEEP)
    for case in CASES:
        for metric, unit in METRICS:
            key = f"{metric}_error"
            selected = [k for k, s in sweeps.items() if k[0] == case and s[0][key] is not None]
            if not selected:
                continue
            label = {"mean": "mean shear", "endpoint": "endpoint shear", "bulk": "bulk speed"}
            targets = [r[f"exact_{metric}_{unit}"] for k in selected for r in sweeps[k]]
            units = "Pa" if unit == "pa" else "m/s"
            lines.extend(["", f"### {case.capitalize()} · {label[metric]}", "",
                          f"Analytical reference {interval(targets, '.7g')} {units}", "",
                          "| Edge | Method | Split | Steps | Δt (ms) | Offsets | Error (%) | Span | "
                          "Max step change | Strip / planar (%) |",
                          "|---:|---|---:|---:|---:|---:|---:|---:|---:|---:|"])
            for k in sorted(selected, key=lambda k: (k[2], k[1], k[3], k[4])):
                _, method, edge, split, steps = k
                sweep = sweeps[k]
                dt = sweep[0]["dt_s"]
                clock = "—" if dt is None else f"{1000*dt:.5g}"
                errors = [100*r[key] for r in sweep]
                span = sweep[0][f"{key}_span"]
                spread = "—" if span is None else f"{100*span:.5g}"
                change = f"{metric}_step_change"
                changes = [abs(r[change]) for r in sweep if r[change] is not None]
                stepsize = f"{100*max(changes):.5g} ({len(changes)})" if changes else "—"
                baseline = f"planar_{key}"
                paired = [r for r in sweep if r[baseline] is not None]
                comparison = "—"
                if paired:
                    worst = max(abs(r[key]) for r in paired)
                    planar = max(abs(r[baseline]) for r in paired)
                    comparison = f"{100*worst:.5g} / {100*planar:.5g} ({len(paired)})"
                lines.append(f"| {edge} | {method} | {split} | {steps} | {clock} | {len(sweep)} | "
                             f"{interval(errors, '+.5g')} | {spread} | {stepsize} | {comparison} |")
    return "\n".join(lines)


def export_html(rows, path):
    marker = "__STRIP_DATA__"
    template = Path(__file__).with_name("wall_strip.html").read_text(encoding="utf-8")
    if template.count(marker) != 1:
        raise ValueError("Missing or ambiguous wall-strip data marker")
    data = json.dumps(rows, allow_nan=False, separators=(",", ":")).replace("<", r"\u003c")
    with Path(path).open("x", encoding="utf-8") as stream:
        stream.write(template.replace(marker, data))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("input", type=Path)
    parser.add_argument("--csv", action="store_true", help="emit all rows with dimensionless errors")
    parser.add_argument("--html", type=Path, help="save an offline chart to a new file")
    args = parser.parse_args()
    try:
        rows = analyse(args.input)
        if args.html:
            export_html(rows, args.html)
        if args.csv:
            writer = csv.DictWriter(sys.stdout, fieldnames=rows[0], lineterminator="\n")
            writer.writeheader()
            writer.writerows(rows)
        else:
            print(table(rows))
    except (OSError, ValueError, csv.Error) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
