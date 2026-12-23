"""Create an offline comparison of completed voxel_turbulent_channel runs.

Pass the output directory, verified DNS directory and one or more history
CSVs. The wall-turbulence view uses the final half of each run, rounded
down to complete blocks. A one-block perturbation is a smoke test only.
The tables also include laminar controls and shorter histories.
"""

import argparse
import csv
import json
from pathlib import Path
from statistics import fmean

import channel_compare as cc


def history(run):
    for b, plane in zip(run.blocks, run.planes, strict=True):
        samples = list(cc._fold([plane]))
        yield {
            **b,
            "drive_pa_m": b.get("drive_pa_m", 1.0),
            "uv": fmean(p.uv for p in samples),
            "uu": fmean(p.uu for p in samples),
        }


def table(path, rows):
    fields = dict.fromkeys(k for row in rows for k in row)
    with path.open("w", encoding="utf-8", newline="") as output:
        writer = csv.DictWriter(output, list(fields), lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)


def analyze(paths, dns):
    names = set()
    charts = []
    tables = {key: [] for key in ("summary", "profiles", "windows", "sensitivity")}
    for path in paths:
        name = path.stem
        if not name or name in names or not name[0].isalnum():
            raise ValueError(f"Invalid or duplicate case name {name!r}")
        names.add(name)
        run = cc.read(path)
        c = run.config
        size = c["window_s"]
        duration = c["blocks"] * size
        turbulent = c["init"] == "rolls" and c["blocks"] > 1
        start = (c["blocks"] + 1) // 2 * size if turbulent else 0.0
        result = cc.compare(run, dns, start=start)
        tables["summary"].append(dict(case=name, **result["summary"]))
        tables["profiles"].extend(dict(case=name, **p) for p in result["profiles"])
        blocks = list(history(run))
        tables["windows"].extend(dict(case=name, **b) for b in blocks)
        if turbulent:
            # Common physical intervals separate sampling from grid changes.
            for lo, hi in [
                (0, 4),
                (4, 8),
                (6, 12),
                (8, 12),
                (12, 16),
                (8, 16),
                (20, 40),
            ]:
                if hi > duration or any(
                    abs(t / size - round(t / size)) > 1e-10 for t in (lo, hi)
                ):
                    continue
                values = cc.compare(run, dns, start=lo, end=hi)
                tables["sensitivity"].append(dict(case=name, **values["summary"]))
            charts.append(dict(name=name, **result, history=blocks))
    if not charts:
        raise ValueError("Include at least one perturbed or quiet multi-block run")
    return charts, tables


def write_report(out, dns, paths):
    charts, tables = analyze(paths, dns)
    page = render(charts)
    out.mkdir(exist_ok=True, parents=True)
    for key, rows in tables.items():
        table(out / (key + ".csv"), rows)
    (out / "index.html").write_text(page, encoding="utf-8")


def render(charts):
    """Render a selected set of profile windows and the full time histories."""
    template = Path(__file__).with_suffix(".html").read_text(encoding="utf-8")
    if template.count("{{DATA}}") != 1:
        raise ValueError("Expected one data slot in channel_report.html")
    payload = json.dumps(charts, allow_nan=False, separators=(",", ":")).replace(
        "<", r"\u003c"
    )
    return template.replace("{{DATA}}", payload)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("dns", type=Path)
    parser.add_argument("histories", type=Path, nargs="+")
    args = parser.parse_args()
    try:
        write_report(args.out, cc.load(args.dns), args.histories)
    except (ValueError, OSError, csv.Error, ArithmeticError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
