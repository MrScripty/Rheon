"""Compare voxel_plate_entrance snapshots over the same physical plate segment.

Velocity, density and the full reference length are one in SI. Each row pairs
the endpoint profile with the impulses from the preceding half second.
"""

import argparse
import csv
import math
from pathlib import Path
from statistics import fmean
import sys

from plate_laminar import blasius


_RE = 25000
_CONFIG = "nx ny height x0 dt_max start".split()
_STATS = _CONFIG + "time steps dt_min dt_peak div_max".split()
_TERMS = "change transport pressure normal shear constrained_shear dual".split()
_META = _STATS + _TERMS + "dual_shift residual closure".split()
_HEADER = _META + "x_index y_index u v p".split()


def _number(text):
    value = float(text)
    if not math.isfinite(value):
        raise ValueError("Nonfinite plate data")
    return value


def _metadata(first, sample, previous_steps):
    if len(first) != len(_HEADER):
        raise ValueError("Unexpected plate row length")
    s = {}
    for key, value in zip(_META, first):
        if key in ("nx", "ny", "steps"):
            s[key] = int(value)
        else:
            s[key] = value if key == "start" else _number(value)
    if not (
        4 <= s["nx"] <= 256
        and 4 <= s["ny"] <= 256
        and s["height"] > 0
        and 0 <= s["x0"] < 0.5
        and s["start"] in ("similarity", "plug" if s["x0"] == 0 else "normal")
    ):
        raise ValueError("Invalid entrance configuration")
    if s["time"] != 0.5 * sample or not 0 <= s["div_max"] <= 1e-7:
        raise ValueError("Invalid sample time or divergence")
    n = s["steps"] - previous_steps
    low, high = s["dt_min"], s["dt_peak"]
    tol = (n + 8) * sys.float_info.epsilon * s["time"]
    if not (
        n >= 1
        and s["steps"] < 2**64
        and 0 < low <= high <= s["dt_max"]
        and (n - 1) * low + high <= 0.5 + tol
        and (n - 1) * high + low >= 0.5 - tol
        and (n > 1 or low == high)
    ):
        raise ValueError("Inconsistent accepted step durations")
    return s


def _impulses(s):
    wall = abs(s["shear"])
    delta = s["dual"] - s["transport"]
    residual = s["change"] - (s["transport"] + s["pressure"] + s["normal"] + s["shear"])
    closure = residual - delta + s["constrained_shear"]
    scale = sum(abs(s[k]) for k in _TERMS)
    tol = 32 * sys.float_info.epsilon * scale
    if not (
        wall > 0
        and math.isfinite(scale)
        and abs(s["residual"] - residual) <= tol
        and abs(s["closure"] - closure) <= tol
    ):
        raise ValueError("Inconsistent momentum report or zero wall impulse")
    return dict(
        shear_ns=s["shear"],
        residual_fraction=s["residual"] / wall,
        constrained_fraction=abs(s["constrained_shear"]) / wall,
        closure_fraction=s["closure"] / wall,
        dual_shift_fraction=s["dual_shift"] / wall,
        dual_shift_error_fraction=(delta - s["dual_shift"]) / wall,
    )


def _relative(pairs):
    return 100 * math.sqrt(
        math.fsum((a - b) ** 2 for a, b in pairs) / math.fsum(b * b for _, b in pairs)
    )


def _profile(s, columns):
    dx, dy = (1 - s["x0"]) / s["nx"], s["height"] / s["ny"]
    coeff = 2 * blasius(0)[2]
    # Use pressure at the bottom cell centre as the wall trace.
    wall_pressure = [col[0][1] for col in columns]
    cf, sampling, velocity = [], [], []
    theta, peak, gradient = [], [], []
    for i, col in enumerate(columns):
        x = s["x0"] + (i + 0.5) * dx
        if not 0.5 <= x <= 0.75:
            continue
        step = dy * math.sqrt(_RE / x)
        if step > 5 or i == 0 or i + 1 == len(columns):
            raise ValueError("Insufficient resolution or upstream extent")
        target = coeff / math.sqrt(_RE * x)
        cf.append((4 * col[0][0] / (_RE * dy), target))
        # The analytic slab mean isolates the bias of the linear wall formula.
        sampling.append((4 * blasius(step)[0] / (step * _RE * dy), target))
        prev = 0.0
        for j, (u, _) in enumerate(col, start=1):
            if j * step > 5:
                break
            f = blasius(j * step)[0]
            velocity.append((u, (f - prev) / step))
            prev = f
        # Keep the full signed deficit, including any speed above U∞.
        theta.append(
            dy * math.fsum(u * (1 - u) for u, _ in col) - coeff * math.sqrt(x / _RE)
        )
        peak.append(max(u for u, _ in col))
        gradient.append((wall_pressure[i + 1] - wall_pressure[i - 1]) / (2 * dx))
    if not cf:
        raise ValueError("No stations in the comparison window")
    return dict(
        stations=len(cf),
        slabs=len(velocity),
        cf_relative_pct=_relative(cf),
        u_relative_pct=_relative(velocity),
        cf_sampling_pct=_relative(sampling),
        cf_bias_pct=100 * (sum(q for q, _ in cf) / sum(r for _, r in cf) - 1),
        u_overshoot_m_s=max(peak) - 1,
        wall_dpdx_pa_m=fmean(gradient),
        inlet_wall_pa=wall_pressure[0],
        inlet_pressure_n_m=dy * math.fsum(p for _, p in columns[0]),
        theta_bias_m=fmean(theta),
    )


def _columns(rows, first, s):
    columns = []
    for i in range(s["nx"]):
        col = []
        for j in range(s["ny"]):
            row = first if i == j == 0 else next(rows, None)
            if row is None or len(row) != len(_HEADER) or row[:-5] != first[:-5]:
                raise ValueError("Incomplete or inconsistent snapshot")
            if (int(row[-5]), int(row[-4])) != (i, j):
                raise ValueError("Missing, duplicated or misplaced plate cell")
            u, _, p = map(_number, row[-3:])
            col.append((u, p))
        columns.append(col)
    return columns


def read(path, expected_samples=None):
    """Read complete snapshots, checking the clock and both impulse balances."""
    path = Path(path)
    results = []
    with path.open(encoding="utf-8", newline="") as stream:
        rows = csv.reader(stream, strict=True)
        try:
            if next(rows, None) != _HEADER:
                raise ValueError("Unexpected entrance header")
            steps = 0
            for sample, first in enumerate(rows, start=1):
                s = _metadata(first, sample, steps)
                if results and any(s[k] != results[0][k] for k in _CONFIG):
                    raise ValueError("Entrance configuration changed")
                steps = s["steps"]
                summary = {k: s[k] for k in _STATS}
                summary.update(_profile(s, _columns(rows, first, s)))
                summary.update(_impulses(s))
                if not all(math.isfinite(summary[k]) for k in summary if k != "start"):
                    raise ValueError("Nonfinite summary")
                results.append(dict(case=path.stem, **summary))
            if not results or expected_samples not in (None, len(results)):
                raise ValueError("Missing or unexpected number of samples")
        except (ValueError, csv.Error, ArithmeticError) as exc:
            raise ValueError(f"{path.name} at line {rows.line_num}: {exc}") from exc
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("cases", type=Path, nargs="+")
    parser.add_argument("--samples", type=int)
    args = parser.parse_args()
    if len({path.stem for path in args.cases}) != len(args.cases):
        parser.error("Case names must be distinct")
    if args.output.exists() and any(args.output.samefile(path) for path in args.cases):
        parser.error("The summary would overwrite an input case")
    rows = [row for path in args.cases for row in read(path, args.samples)]
    with args.output.open("w", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=rows[0])
        writer.writeheader()
        writer.writerows(rows)


if __name__ == "__main__":
    main()
