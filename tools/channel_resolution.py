"""Compare fixed-flow channel histories on the native grid and a common 3D filter.

Run channel_resolution.py OUT LM180 CASE.csv ... . Optional --window START END
in seconds may be repeated. Default intervals use the channel refinement study.
The reference supplies slab-averaged one-point statistics only.
"""

import argparse
import csv
from itertools import combinations
import json
import math
from pathlib import Path
from statistics import fmean

import channel_compare as cc
import channel_report
import channel_sampling

WINDOWS = ((24, 56), (24, 40), (40, 56), (56, 88), (24, 88))


def _near(rows, key):
    """Fraction of integrated squared profile error in the first eighth."""
    errors = [(p[key] - p["slab_" + key]) ** 2 for p in rows]
    # Regard the error in the slab average as piecewise constant. Split a
    # cut slab in proportion to how much of its thickness lies in the band.
    numer = math.fsum(
        e * min(1, max(0, len(rows) / 8 - i)) for i, e in enumerate(errors)
    )
    return channel_sampling._percent(numer, math.fsum(errors))


def _coarsen(rows, height):
    """Pool raw first and second moments without applying a velocity filter."""
    for j in range(0, len(rows), height):
        yield tuple(map(fmean, zip(*rows[j : j + height], strict=True)))


def box_profiles(run, native, start, end):
    """Compare filtered, pooled and separately centred statistics at each height."""
    if not run.filtered:
        return []
    c = run.config
    height = c["ny"] // c["filter_ny"]
    pooled = cc._fold([list(_coarsen(p, height)) for p in run.planes[start:end]])
    filtered = cc._fold(run.filtered[start:end])
    result = []
    for j, (p, f) in enumerate(zip(pooled, filtered, strict=True)):
        fine = native[j * height : (j + 1) * height]
        cc._agree(f.u, p.u, "filtered streamwise speed")
        out = dict(y_plus=(2 * j + 1) * c["re_tau"] / c["filter_ny"], **f._asdict())
        for key in ("uu", "vv", "ww", "uv"):
            local = fmean(row[key] for row in fine)
            broad = getattr(p, key)
            after = getattr(f, key)
            out["native_" + key] = local
            out["pooled_" + key] = broad
            out["loss_" + key] = broad - after
            out["mean_gradient_" + key] = broad - local
        result.append(out)
    return result


def analyse(run, dns, start, end):
    c = run.config
    if c["init"] != "rolls" or "bulk_target_m_s" not in c:
        raise ValueError("Expected a perturbed fixed-flow channel")
    native = cc.compare(run, dns, start=start, end=end)
    channel_sampling._spatial(native, dns)
    s, rows = native["summary"], native["profiles"]
    lo, hi = (cc._index(t, c["window_s"]) for t in (start, end))
    boxes = box_profiles(run, rows, lo, hi)
    metrics = {
        k: s[k]
        for k in (
            "start_s",
            "end_s",
            "steps",
            "retries",
            "wall_pa",
            "cf_bias_pct",
            "u_slab_relative_pct",
            "uu_slab_relative_pct",
            "uv_slab_relative_pct",
            "vv_slab_relative_pct",
            "ww_slab_relative_pct",
            "max_divergence",
            "max_impulse_defect_ns",
            "resolved_tke",
        )
    }
    metrics["dt_mean_s"] = (end - start) / s["steps"]
    metrics["near_uu_pct"] = _near(rows, "uu")
    metrics["near_uv_pct"] = _near(rows, "uv")
    metrics["first_uu_shape_error"] = rows[0]["uu"] - rows[0]["slab_uu"]
    metrics["first_u_error"] = rows[0]["u"] - rows[0]["slab_u"]
    if boxes:
        for key in ("uu", "uv"):
            for prefix in ("", "native_", "pooled_", "loss_", "mean_gradient_"):
                metrics["box_" + prefix + key] = fmean(p[prefix + key] for p in boxes)
    return dict(**metrics, native=rows, boxes=boxes)


def _rms_difference(a, b, key):
    return math.sqrt(fmean((x[key] - y[key]) ** 2 for x, y in zip(a, b, strict=True)))


def differences(first, second):
    """Pair only common time intervals. Each signed scalar is second minus first."""
    a, b = first["config"], second["config"]
    same = all(a[k] == b[k] for k in ("nx", "ny", "nz"))
    common = all(k in a and a[k] == b.get(k) for k in cc._FILTER)
    for x in first["windows"]:
        for y in second["windows"]:
            if any(x[k] != y[k] for k in ("start_s", "end_s")):
                continue
            row = dict(
                first=first["name"],
                second=second["name"],
                start_s=x["start_s"],
                end_s=x["end_s"],
                wall_change_pa=y["wall_pa"] - x["wall_pa"],
                cf_change_points=y["cf_bias_pct"] - x["cf_bias_pct"],
            )
            for tag, available in [("native", same), ("boxes", common)]:
                if available:
                    for key in ("u", "uu", "uv"):
                        row[tag + "_" + key + "_rms"] = _rms_difference(
                            x[tag], y[tag], key
                        )
            yield row


def report(paths, dns, out, windows=None):
    explicit = windows is not None
    windows = WINDOWS if windows is None else windows
    if (
        not windows
        or len(set(map(tuple, windows))) != len(windows)
        or any(not (0 <= a < b < math.inf) for a, b in windows)
    ):
        raise ValueError("Expected distinct increasing time intervals")
    cases = []
    names = set()
    outputs = {
        (out / f).resolve()
        for f in ("summary.csv", "native.csv", "boxes.csv", "pairs.csv", "index.html")
    }
    for path in paths:
        if path.resolve() in outputs:
            raise ValueError("Report would overwrite a channel history")
        if path.stem in names or not path.stem[0].isalnum():
            raise ValueError("Invalid or duplicate case name")
        names.add(path.stem)
        run = cc.read(path)
        c = run.config
        if cases and any(
            c.get(k) != cases[0]["config"].get(k)
            for k in (*cc._BOX, "re_tau", "bulk_target_m_s")
        ):
            raise ValueError("Expected one physical domain, bulk speed and reference")
        end = run.blocks[-1]["end_s"]
        selected = [
            analyse(run, dns, a, b) for a, b in windows if b <= end + 32 * math.ulp(end)
        ]
        if not selected:
            raise ValueError(f"No complete selected window for {path.name}")
        cases.append(dict(name=path.stem, config=c, windows=selected))
    if not cases:
        raise ValueError("Expected at least one channel history")
    if explicit and max(len(c["windows"]) for c in cases) != len(windows):
        raise ValueError("No history covers a requested interval")
    if not any(w["boxes"] for case in cases for w in case["windows"]):
        raise ValueError("Provide at least one history with --filter=NXxNYxNZ")
    template = Path(__file__).with_suffix(".html").read_text(encoding="utf-8")
    if template.count("{{DATA}}") != 1:
        raise ValueError("Expected one data slot in channel_resolution.html")
    out.mkdir(parents=True, exist_ok=True)
    summaries = []
    tables = {"boxes": [], "native": []}
    for case in cases:
        for sample in case["windows"]:
            summaries.append(
                dict(
                    case=case["name"],
                    **case["config"],
                    **{k: v for k, v in sample.items() if k not in tables},
                )
            )
            for key, rows in tables.items():
                rows.extend(
                    dict(
                        case=case["name"],
                        start_s=sample["start_s"],
                        end_s=sample["end_s"],
                        **p,
                    )
                    for p in sample[key]
                )
    for key, rows in tables.items():
        channel_report.table(out / (key + ".csv"), rows)
    channel_report.table(out / "summary.csv", summaries)
    pairs = [r for x, y in combinations(cases, 2) for r in differences(x, y)]
    channel_report.table(out / "pairs.csv", pairs)
    data = json.dumps(cases, allow_nan=False, separators=(",", ":")).replace(
        "<", r"\u003c"
    )
    (out / "index.html").write_text(
        template.replace("{{DATA}}", data), encoding="utf-8"
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("dns", type=Path)
    parser.add_argument("histories", type=Path, nargs="+")
    parser.add_argument(
        "--window", nargs=2, type=float, action="append", metavar=("START", "END")
    )
    args = parser.parse_args()
    try:
        report(args.histories, cc.load(args.dns), args.out, args.window)
    except (OSError, ValueError, ArithmeticError, csv.Error) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
