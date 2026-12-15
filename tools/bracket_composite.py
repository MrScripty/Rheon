"""Compare matched open bracket runs on uniform and nested grids.

Use --reference EDGE=NAME.budget.csv for each uniform fine grid and
LABEL=NAME.budget.csv for each nested run. The companion history must
have the same stem. Select one accepted step boundary with --split-s.
"""

import argparse
import csv
import io
import json
import math
from pathlib import Path

from bracket_startup import AVERAGED_BUDGET, BUDGET, DUAL, TRACES, budget_method, read_budget, same_time
from compare_bracket_walls import read_history

BASE = (*BUDGET, *DUAL, *TRACES, "integrated")
BOUNDS = ("low_x", "low_y", "low_z", "high_x", "high_y", "high_z")
INTERFACE = ("interface_advection_x_ns", "advection_into_fine_x_ns",
             "interface_viscosity_x_ns", "matched_pressure_x_ns",
             "pressure_feedback_x_ns", "interface_pressure_x_ns",
             "trace_reset_x_ns", "perimeter_advection_x_ns", "perimeter_viscosity_x_ns")
NESTED = ("parent_edge", *BOUNDS, "expanded", "momentum_after_transfer_x_ns",
          "transfer_x_ns", "transfer_closure_x_ns", *INTERFACE, "pressure_work_residual_j")


def footprint(v, previous, edge, expanded, where):
    """Validate block ownership and the independently measured growth impulse."""
    bounds = tuple(v[k] for k in BOUNDS)
    if v["parent_edge"] != edge or any(not x.is_integer() for x in bounds):
        raise ValueError(f"Invalid parent or block coordinates in {where}")
    lo, hi = bounds[:3], bounds[3:]
    for d in range(3):
        if not 0 <= lo[d] < hi[d] <= edge or (lo[d] == 0) != (hi[d] == edge):
            raise ValueError(f"Invalid block extent in {where}")
        if previous and (previous[BOUNDS[d]] < lo[d] or previous[BOUNDS[d+3]] > hi[d]):
            raise ValueError(f"Shrinking block in {where}")
    changed = previous is not None and bounds != tuple(previous[k] for k in BOUNDS)
    if changed != expanded or v["expanded"] != int(expanded):
        raise ValueError(f"Growth flag disagrees with block or history in {where}")
    before = v["momentum_before_x_ns"]
    transferred = v["momentum_after_transfer_x_ns"]
    jump = v["transfer_x_ns"]
    error = v["transfer_closure_x_ns"]
    if not changed and (transferred != before or jump or error):
        raise ValueError(f"Unexpected spatial transfer in {where}")
    if abs(math.fsum((transferred, -before, -jump, -error))) > 8 * math.ulp(
            max(map(abs, (transferred, before, jump, error)))):
        raise ValueError(f"Incorrect transfer closure in {where}")
    if lo == (0, 0, 0) and (v.get("pressure_work_residual_j") is not None
                          or any(v[key] for key in INTERFACE)):
        raise ValueError(f"Whole-domain fine run has artificial interface terms in {where}")
    if lo != (0, 0, 0) and previous and (
            (v["pressure_work_residual_j"] is None) != (previous["pressure_work_residual_j"] is None)):
        raise ValueError(f"Changing pressure work availability on a partial block in {where}")
    if lo[0] != 0:
        return 0.
    return (hi[1] - lo[1]) * (hi[2] - lo[2]) / edge**2


def load(spec, split, uniform):
    label, filename = spec.split("=", 1)
    path = Path(filename)
    if not path.name.endswith(".budget.csv") or not label.strip() or len(label) > 64:
        raise ValueError("Supply EDGE=NAME.budget.csv or LABEL=NAME.budget.csv")
    with path.open(encoding="utf-8", newline="") as stream:
        reader = csv.DictReader(stream, strict=True)
        header = set(reader.fieldnames or [])
        columns = (*AVERAGED_BUDGET, *DUAL, *TRACES, "integrated") if "averaged" in header else BASE
        if not set(columns).issubset(header) or (not uniform and not set(NESTED).issubset(header)):
            raise ValueError(f"Incomplete momentum audit in {path}")
        if uniform and header.intersection(NESTED):
            raise ValueError("A reference must be a uniform budget")
        first = last = next(reader, None)
        if first is None:
            raise ValueError(f"Empty budget in {path}")
        for count, last in enumerate(reader, 2):
            if count > 32768:
                raise ValueError(f"Excessive step count in {path}")
    edge = int(label if uniform else first["parent_edge"])
    if not 8 <= edge <= 128:
        raise ValueError("Expected a grid edge between 8 and 128")
    if uniform:
        label = f"Uniform {edge}³"
    elif not label[0].isalnum() or any(not (c.isalnum() or c in " +_-().") for c in label):
        raise ValueError("Use a short descriptive run label")
    wall = path.with_suffix("").with_suffix(".csv")
    h = read_history(wall, float(last["time_s"]))
    if "transport" not in h or (uniform and any(h["expanded"])):
        raise ValueError(f"Incompatible open history for {path}")
    method = budget_method(first)
    rows = []

    def accept(i, values, where):
        row = {key: values[key] for key in columns}
        if not uniform:
            row.update({key: values.get(key) for key in NESTED})
            area = footprint(row, rows[-1] if rows else None, edge, h["expanded"][i], where)
        rows.append(row)
        return None if uniform else area

    _, ramp, _, _ = read_budget(path, h, method, edge, composite=accept)
    if (not any(same_time(t, split) for t in h["time"][:-1])
            or (ramp > split and not same_time(ramp, split))):
        raise ValueError(f"Split must be an accepted interior time at or after ramp end in {path}")
    ref = label if uniform else f"Uniform {2*edge}³"
    return dict(label=label, edge=edge, uniform=uniform, reference=ref, split_s=split, rows=rows)


def compare(references, nested, split):
    if not references or not nested or not math.isfinite(split) or split <= 0:
        raise ValueError("Supply a positive split, uniform reference and nested run")
    runs = [load(spec, split, True) for spec in references]
    runs.extend(load(spec, split, False) for spec in nested)
    names = {r["label"] for r in runs}
    if len(names) != len(runs):
        raise ValueError("Run labels and reference edges must be unique")
    refs = {r["label"] for r in runs if r["uniform"]}
    expected = {r["reference"] for r in runs if not r["uniform"]}
    if refs != expected:
        raise ValueError("Each parent edge N needs exactly one matching uniform 2N reference")
    keys = ("time_s", "dt_s", "target_m_s", "ramp_s", "planar", "averaged", "integrated")
    def protocol(run):
        return [tuple(row.get(key) for key in keys) for row in run["rows"]]
    clock = protocol(runs[0])
    if any(protocol(r) != clock for r in runs[1:]):
        raise ValueError("Use identical accepted clocks, wall methods and inlet histories")
    return runs


def windows(runs):
    by_name = {r["label"]: r for r in runs}
    for run in runs:
        steps = run["rows"]
        reference = by_name[run["reference"]]["rows"]
        split = next(i+1 for i, r in enumerate(steps) if same_time(r["time_s"], run["split_s"]))
        for period, span in (("startup", slice(0, split)), ("hold", slice(split, None))):
            rows = steps[span]
            duration = math.fsum(r["dt_s"] for r in rows)
            def total(key):
                return math.fsum(r.get(key, 0.) for r in rows)
            def peak(key):
                return max(abs(r.get(key, 0.)) for r in rows)
            def drag(row):
                return row["pressure_x_n"] + row["viscous_x_n"]
            impulse = total("solid_pressure_x_ns") + total("solid_viscosity_x_ns")
            work = [r["pressure_work_residual_j"] for r in rows
                    if r.get("pressure_work_residual_j") is not None]
            # Count grid slots including dry cells. The parent is still allocated
            # under the block. Growth is monotone so the last grid is largest.
            n = run["edge"]
            child = math.prod(2 * int(rows[-1]["high_"+d] - rows[-1]["low_"+d])
                              for d in "xyz") if not run["uniform"] else 0
            yield dict(
                case=run["label"], reference=run["reference"], window=period, steps=len(rows),
                expansions=int(total("expanded")), duration_s=duration,
                peak_grid_cells=n**3 + child,
                peak_composite_cells=n**3 + 7*child//8,
                mean_drag_n=impulse/duration,
                mean_reaction_n=(impulse-total("residual_x_ns"))/duration,
                peak_drag_difference_n=max(abs(drag(r)-drag(f)) for r, f in zip(rows, reference[span])),
                peak_transfer_ns=peak("transfer_x_ns"), transfer_ns=total("transfer_x_ns"),
                peak_transfer_closure_ns=peak("transfer_closure_x_ns"),
                peak_interface_advection_ns=peak("interface_advection_x_ns"),
                peak_interface_viscosity_ns=peak("interface_viscosity_x_ns"),
                peak_interface_pressure_ns=peak("interface_pressure_x_ns"),
                peak_trace_reset_ns=peak("trace_reset_x_ns"),
                peak_perimeter_advection_ns=peak("perimeter_advection_x_ns"),
                peak_perimeter_viscosity_ns=peak("perimeter_viscosity_x_ns"),
                work_steps=len(work), pressure_work_j=math.fsum(work) if work else None,
                surface_residual_ns=total("residual_x_ns"), peak_closure_ns=peak("closure_x_ns"))


def study(references, nested, split, as_csv=False, html=None):
    runs = compare(references, nested, split)
    if html is not None:
        if as_csv:
            raise ValueError("Choose one output format")
        template = Path(__file__).with_suffix(".html").read_text(encoding="utf-8")
        marker = "__COMPOSITE_DATA__"
        if template.count(marker) != 1:
            raise ValueError("Missing or ambiguous composite data placeholder")
        data = json.dumps(runs, allow_nan=False, separators=(",", ":")).replace("<", r"\u003c")
        with Path(html).open("x", encoding="utf-8") as output:
            output.write(template.replace(marker, data))
        return f"Wrote {len(runs)} runs to {html}"
    rows = list(windows(runs))
    if as_csv:
        result = io.StringIO()
        writer = csv.DictWriter(result, fieldnames=rows[0], lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)
        return result.getvalue().rstrip()
    lines = ["# Composite bracket impulse", "",
             "The reference has the same spacing as the child. Drag and reaction are time-weighted means. "
             "Transfer measures the largest absolute momentum change during expansion. "
             "Closure uses the discrete operator impulses. All components are along +X.", "",
             "| Run | Window | Growths | Drag (mN) | Reaction (mN) | Peak drag gap (mN) | Peak transfer (N·s) | Peak closure (N·s) |",
             "|---|---|---:|---:|---:|---:|---:|---:|"]
    for r in rows:
        lines.append(f"| {r['case']} | {r['window']} | {r['expansions']} | {1e3*r['mean_drag_n']:.6g} "
                     f"| {1e3*r['mean_reaction_n']:.6g} | {1e3*r['peak_drag_difference_n']:.6g} "
                     f"| {r['peak_transfer_ns']:.3e} | {r['peak_closure_ns']:.3e} |")
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", action="append", required=True, metavar="EDGE=NAME.budget.csv")
    parser.add_argument("--split-s", type=float, required=True)
    output = parser.add_mutually_exclusive_group()
    output.add_argument("--csv", action="store_true")
    output.add_argument("--html", type=Path)
    parser.add_argument("runs", nargs="+", metavar="LABEL=NAME.budget.csv")
    args = parser.parse_args()
    try:
        print(study(args.reference, args.runs, args.split_s, args.csv, args.html))
    except (OSError, KeyError, ValueError, TypeError, OverflowError, csv.Error) as err:
        parser.error(str(err))


if __name__ == "__main__":
    main()
