"""Report wall-normal transport of X momentum in fixed-flow resident channels.

Positive stresses transport momentum towards the nearer wall. The exported
advective term is the actual time-integrator flux. The DNS covariance is a
point statistic and does not have the same filter. See the channel study.
"""

import argparse
import csv
import json
import math
from pathlib import Path
from statistics import fmean

import channel_compare as cc
import channel_report
import channel_sampling

_COMPONENTS = ("molecular_pa", "modeled_pa", "advective_pa")


def _integral(rows, key):
    # Divide the trapezoidal integral across the half-height by the
    # integral of the nominal equilibrium shear, 1/2 Pa m.
    return math.fsum(a[key] + b[key] for a, b in zip(rows, rows[1:])) / (len(rows) - 1)


def fold(series, dns, begin, end):
    """Fold signed interface stresses, including the unexported top face."""
    if not series.layers or not 0 <= begin < end <= len(series.layers):
        raise ValueError("Expected a resident history and complete blocks")
    blocks = series.blocks[begin:end]
    planes = series.layers[begin:end]
    n = series.config["ny"]
    interface = []
    for j in range(n):
        interface.append({k: fmean(row[j][k] for row in planes) for k in _COMPONENTS})
    interface.append(
        dict(
            molecular_pa=-fmean(b["high_pa"] for b in blocks),
            modeled_pa=0.0,
            advective_pa=0.0,
        )
    )
    # The gradient of applied shear also includes local storage and
    # periodic pressure. Independently integrate that balance from each wall.
    drive = fmean(b.get("drive_pa_m", 1.0) for b in blocks)
    duration = series.config["window_s"] * (end - begin)
    result = []
    predicted = (interface[0]["molecular_pa"] - interface[n]["molecular_pa"]) * 0.5
    for j in range(n // 2 + 1):
        y = 2 * j / n
        shear = {k: 0.5 * (interface[j][k] - interface[n - j][k]) for k in _COMPONENTS}
        total = math.fsum(shear.values())
        adv = -dns.at(y).uv
        result.append(
            dict(
                y=y,
                y_plus=y * dns.re_tau,
                **shear,
                total_pa=total,
                reference_pa=1 - y,
                ref_advective_pa=adv,
                ref_molecular_pa=1 - y - adv,
                momentum_pa=predicted,
                defect_pa=total - predicted,
            )
        )
        if j < n // 2:

            def storage(k):
                pressure = math.fsum(row[k]["pressure_delta"] for row in planes)
                return (
                    planes[-1][k]["layer_end"] - planes[0][k]["layer_start"] - pressure
                ) / duration

            predicted += (storage(j) + storage(n - j - 1) - 2 * drive) / n
    return result


def analyse(run, dns, start=24, end=56):
    comparison = channel_sampling.analyse(run, dns, start=start, end=end)
    size = run.config["window_s"]
    left, right = cc._index(start, size), cc._index(end, size)
    layers = fold(run, dns, left, right)
    summary = comparison["summary"]
    blocks = run.blocks[left:right]
    for key in _COMPONENTS + ("total_pa", "ref_advective_pa", "ref_molecular_pa"):
        summary["integral_" + key.removesuffix("_pa")] = _integral(layers, key)
    for key in cc._CHECKS:
        summary[key] = max(b[key] for b in blocks)
    summary.update(
        max_flux_defect_pa=max(abs(p["defect_pa"]) for p in layers),
        max_linear_gap_pa=max(
            abs(p["total_pa"] - (1 - p["y"]) * summary["wall_pa"]) for p in layers
        ),
        min_drive_pa_m=min(b.get("drive_pa_m", 1.0) for b in blocks),
        max_drive_pa_m=max(b.get("drive_pa_m", 1.0) for b in blocks),
    )
    history = list(channel_report.history(run))
    return {
        key: comparison[key]
        for key in ("summary", "earlier", "later", "drift", "profiles")
    } | dict(history=history, layers=layers)


def report(paths, dns, out, start=24.0, end=56.0):
    cases = []
    names = set()
    for path in paths:
        if path.stem in names or not path.stem[0].isalnum():
            raise ValueError("Invalid or duplicate case name")
        names.add(path.stem)
        run = cc.read(path)
        if "bulk_target_m_s" not in run.config:
            raise ValueError(
                "The pressure drive comparison requires fixed flow (--bulk)"
            )
        if cases and cases[0]["summary"]["window_s"] != run.config["window_s"]:
            raise ValueError(
                "Use equal block lengths for the pressure drive comparison"
            )
        cases.append(dict(name=path.stem, **analyse(run, dns, start, end)))
    if not cases:
        raise ValueError("Missing histories")
    template = Path(__file__).with_suffix(".html").read_text(encoding="utf8")
    if template.count("{{DATA}}") != 1:
        raise ValueError("Expected one data slot in channel_flux.html")
    out.mkdir(parents=True, exist_ok=True)
    data = json.dumps(cases, allow_nan=False, separators=(",", ":")).replace(
        "<", r"\u003c"
    )
    (out / "index.html").write_text(template.replace("{{DATA}}", data), encoding="utf8")
    (out / "profiles.html").write_text(channel_report.render(cases), encoding="utf8")
    for key in ("profiles", "history"):
        channel_report.table(
            out / (key + ".csv"),
            [dict(case=c["name"], **row) for c in cases for row in c[key]],
        )
    channel_report.table(
        out / "summary.csv", [dict(case=c["name"], **c["summary"]) for c in cases]
    )
    channel_report.table(
        out / "layers.csv",
        [dict(case=c["name"], **p) for c in cases for p in c["layers"]],
    )
    channel_report.table(
        out / "drift.csv", [dict(case=c["name"], **c["drift"]) for c in cases]
    )
    channel_report.table(
        out / "intervals.csv",
        [dict(case=c["name"], **c[k]) for c in cases for k in ("earlier", "later")],
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("dns", type=Path)
    parser.add_argument("histories", type=Path, nargs="+")
    parser.add_argument("--start", type=float, default=24)
    parser.add_argument("--end", type=float, default=56)
    args = parser.parse_args()
    try:
        report(args.histories, cc.load(args.dns), args.out, args.start, args.end)
    except (OSError, ValueError, csv.Error, ArithmeticError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
