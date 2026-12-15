"""Compare LM180 slab averages and disjoint channel sampling intervals.

Use a checked voxel_turbulent_channel CSV and the pair from channel_dns.py.
The output describes sensitivity to reference sampling, time and seed.
It cannot establish statistical stationarity or a filtered DNS stress.
See channel_sampling.md for the estimators and units.
"""

import argparse
import csv
import json
import math
from pathlib import Path
from statistics import fmean

import channel_compare as channel
from channel_dns import Reference, Sample, load


def slab(dns: Reference, lo: float, hi: float) -> tuple[Sample, float]:
    """Average the local profiles and return Var_y(U) over one inward interval."""
    if not 0 <= lo < hi <= 1:
        raise ValueError("Expected a nonempty wall-distance interval within [0, 1]")
    cuts = [lo, *(y for y in dns.y if lo < y < hi), hi]
    pieces = [
        ((b - a) / (hi - lo), dns.at(a), dns.at(b))
        for a, b in zip(cuts[:-1], cuts[1:], strict=True)
    ]
    average = Sample(
        *(
            math.fsum(w * (a[i] + b[i]) / 2 for w, a, b in pieces)
            for i in range(len(Sample._fields))
        )
    )

    # The squared deviation about the slab mean is quadratic on each piece.
    # Integrating deviations avoids subtracting two large raw moments.
    def square(a, b):
        return (a * a + a * b + b * b) / 3

    mean_variance = math.fsum(
        w * square(a.u - average.u, b.u - average.u) for w, a, b in pieces
    )
    return average, mean_variance


def _rms(values):
    return math.sqrt(fmean(x * x for x in values))


def _percent(value, reference):
    return 100 * value / reference if reference else None


def _spatial(result, dns):
    summary = result["summary"]
    rows = result["profiles"]
    n = len(rows)
    for j, row in enumerate(rows):
        lo, hi = j / n, (j + 1) / n
        means, extra = slab(dns, lo, hi)
        row.update(y_lo=lo, y_hi=hi, mean_variance=extra, pooled_uu=means.uu + extra)
        row.update({"slab_" + key: v for key, v in means._asdict().items()})

    summary.update(
        point_bulk=fmean(r["ref_u"] for r in rows),
        slab_bulk=fmean(r["slab_u"] for r in rows),
        slab_slope_pa=rows[0]["slab_u"] / rows[0]["y_plus"],
    )
    for key in Sample._fields:
        point = "ref_" + key
        target = "slab_" + key
        shift = _rms(r[target] - r[point] for r in rows)
        summary[key + "_slab_shift_pct"] = _percent(shift, _rms(r[point] for r in rows))
        error = _rms(r[key] - r[target] for r in rows)
        summary[key + "_slab_rms"] = error
        summary[key + "_slab_relative_pct"] = _percent(
            error, _rms(r[target] for r in rows)
        )
    error = _rms(r["uu"] - r["pooled_uu"] for r in rows)
    summary["uu_pooled_rms"] = error
    summary["uu_pooled_relative_pct"] = _percent(
        error, _rms(r["pooled_uu"] for r in rows)
    )


def _change(first, second):
    """Signed scalar differences and unsigned profile separations in wall units."""
    keys = (
        "drive_pa_m",
        "wall_pa",
        "low_pa",
        "high_pa",
        "wall_force_n",
        "bulk",
        "cf",
        "resolved_tke",
        "resolved_uv",
    )
    out = {k: second["summary"][k] - first["summary"][k] for k in keys}
    for key in Sample._fields:
        rows = first["profiles"]
        distance = _rms(
            b[key] - a[key] for a, b in zip(rows, second["profiles"], strict=True)
        )
        out[key + "_rms"] = distance
        out[key + "_relative_pct"] = _percent(
            distance, _rms(r["slab_" + key] for r in rows)
        )
    return out


def _run(series, dns, start, end, window):
    c = series.config
    if c["init"] != "rolls":
        raise ValueError("LM180 sampling requires a rolls case")
    dt = c["window_s"]
    begin, stop = (channel._index(t, dt) for t in (start, end))
    if not 0 <= begin < stop <= c["blocks"]:
        raise ValueError("Invalid selected interval")
    count = stop - begin
    if window is None and count % 2:
        raise ValueError("Choose an explicit --window for an odd number of blocks")
    size = count // 2 if window is None else channel._index(window, dt)
    if not 0 < 2 * size <= count:
        raise ValueError(
            "Two complete disjoint windows must fit in the selected interval"
        )
    area = c.get("lx_m", 2 * math.tau) * c.get("lz_m", math.tau)

    def measure(left, right):
        # Centre the raw moments again over each interval. Combining the two
        # variances would discard the change of mean between the windows.
        result = channel.compare(series, dns, start=left * dt, end=right * dt)
        summary = result["summary"]
        summary["wall_force_n"] = 2 * area * summary["wall_pa"]
        _spatial(result, dns)
        return result

    whole = measure(begin, stop)
    earlier = measure(stop - 2 * size, stop - size)
    later = measure(stop - size, stop)
    whole.update(
        earlier=earlier["summary"],
        later=later["summary"],
        drift=_change(earlier, later),
    )
    return whole


def _check_seeds(a, b):
    if a["seed"] == b["seed"] or min(a["amplitude"], b["amplitude"]) <= 0:
        raise ValueError(
            "A seed comparison requires distinct seeds and nonzero perturbations"
        )
    # The optional box sampler only observes the state. Native plane
    # comparisons remain valid when just one run also recorded boxes.
    for key in sorted((a.keys() | b.keys()) - {"seed", "blocks", *channel._FILTER}):
        if a.get(key) != b.get(key):
            raise ValueError(f"Seed comparison also changes {key}")


def analyse(series, dns, *, start, end, window=None, other=None):
    """Compare the selected interval, its last two windows and an optional seed."""
    if not (
        math.isfinite(start)
        and math.isfinite(end)
        and (window is None or math.isfinite(window))
    ):
        raise ValueError("Expected finite times in seconds")
    if other is not None:
        _check_seeds(series.config, other.config)
    result = _run(series, dns, start, end, window)
    if other is not None:
        second = _run(other, dns, start, end, window)
        result.update(other=second, seed_change=_change(result, second))
    result["limitations"] = [
        "The one-point profiles cannot determine a three-dimensional filtered covariance.",
        "Window and seed differences are diagnostics. They cannot establish stationarity.",
    ]
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("history", type=Path)
    parser.add_argument("--dns", type=Path, required=True)
    parser.add_argument(
        "--start", type=float, required=True, help="Selection start in s"
    )
    parser.add_argument("--end", type=float, required=True, help="Selection end in s")
    parser.add_argument(
        "--window",
        type=float,
        help="Seconds per trailing window, default half of selection",
    )
    parser.add_argument("--other", type=Path, help="Matched history from a second seed")
    args = parser.parse_args()
    try:
        result = analyse(
            channel.read(args.history),
            load(args.dns),
            start=args.start,
            end=args.end,
            window=args.window,
            other=channel.read(args.other) if args.other is not None else None,
        )
        print(json.dumps(result, indent=2, allow_nan=False))
    except (ArithmeticError, csv.Error, OSError, ValueError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
