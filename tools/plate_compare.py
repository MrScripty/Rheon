"""Compare voxel_sst_plate histories with the KTH smooth flat plate DNS.

Usage: python3 -B -S tools/plate_compare.py OUTPUT DNS_DIR CASE.csv ...
See plate_compare.md for sampling conventions, limits and clock checks.
"""

import argparse
import csv
import math
from pathlib import Path
from statistics import fmean
import sys
from typing import NamedTuple

import plate_reference


_CONFIG = "nx ny height re_l k_inf omega_inf dt_max lid donor".split()
_STATS = (
    "time steps retries dt_min dt_peak div_max courant k_defect omega_defect "
    "work molecular uncapped produced k_in k_out k_wall k_sink k_before k_after wall_drag"
).split()
_HEADER = _CONFIG + _STATS + "x_index y_index u v k omega p".split()
_PERIOD = 0.5


class Cell(NamedTuple):
    u: float
    v: float
    k: float
    omega: float
    p: float


class Snapshot(NamedTuple):
    stats: dict
    columns: tuple[tuple[Cell, ...], ...]


class Run(NamedTuple):
    case: str
    config: dict
    samples: tuple[Snapshot, ...]


def _require(valid, message):
    if not valid:
        raise ValueError(message)


def _boolean(text):
    _require(text in ("true", "false"), "Expected a Rust boolean")
    return text == "true"


def _number(text):
    value = float(text)
    _require(math.isfinite(value), "Nonfinite plate data")
    return value


def _config(raw, matched):
    c = dict(zip(_CONFIG, raw, strict=True))
    for key in ("nx", "ny"):
        c[key] = int(c[key])
        _require(4 <= c[key] <= 256, "Invalid plate grid")
    for key in ("lid", "donor"):
        c[key] = _boolean(c[key])
    for key in ("height", "re_l", "k_inf", "omega_inf", "dt_max"):
        x = c[key] = _number(c[key])
        _require(
            x >= sys.float_info.min or (key == "k_inf" and x == 0),
            f"Invalid plate setting {key}",
        )
    return dict(c, matched=matched)


def _balance(s):
    return math.fsum(
        (
            s["k_after"],
            -s["k_before"],
            -s["produced"],
            s["k_sink"],
            -s["k_wall"],
            -s["k_in"],
            s["k_out"],
        )
    )


def _validate(config, snapshot, previous, sample):
    s, columns = snapshot
    _require(s["time"] == _PERIOD * sample, "Missing or mistimed plate snapshot")
    n = s["steps"] - (previous["steps"] if previous else 0)
    _require(
        n >= 1 and s["steps"] < 2**64 and 0 <= s["retries"] <= 7 * n,
        "Invalid cumulative steps or retries",
    )
    low, high = s["dt_min"], s["dt_peak"]
    # Both extrema must actually occur in this half-second interval.
    tol = (n + 8) * sys.float_info.epsilon * s["time"]
    _require(
        0 < low <= high <= config["dt_max"]
        and (n - 1) * low + high <= _PERIOD + tol
        and (n - 1) * high + low >= _PERIOD - tol
        and (n > 1 or low == high),
        "Inconsistent accepted step durations",
    )
    _require(
        0 <= s["div_max"] <= 1e-7 and 0 <= s["courant"] <= 0.95,
        "Exceeded projection or scalar stability bound",
    )
    _require(
        math.isclose(
            s["k_before"],
            previous["k_after"] if previous else config["k_inf"],
            rel_tol=1e-14,
        ),
        "Discontinuous mean k",
    )
    k_mean = fmean(c.k for col in columns for c in col)
    _require(
        math.isclose(s["k_after"], k_mean, rel_tol=1e-12),
        "Mean k disagrees with the profile",
    )
    magnitudes = "work molecular uncapped produced k_in k_out k_sink".split()
    _require(
        s["k_wall"] <= 0 and all(s[key] >= 0 for key in magnitudes),
        "Invalid sign in the energy budget",
    )
    # Summation of accepted-step contributions is ordinary f64 in the driver.
    rel = (256 + 8 * n) * sys.float_info.epsilon
    terms = "k_before k_after produced k_sink k_wall k_in k_out".split()
    scale = math.fsum(abs(s[key]) for key in terms)
    _require(abs(_balance(s)) <= rel * scale, "Unbalanced interval k budget")
    _require(
        s["k_in"] >= (1 - rel) * _PERIOD * config["k_inf"],
        "Missing prescribed k influx",
    )
    wall_omega = 3200 / config["re_l"] / (config["height"] / config["ny"]) ** 2
    omega_scale = max(
        wall_omega, config["omega_inf"], max(c.omega for col in columns for c in col)
    )
    _require(
        math.isfinite(omega_scale)
        and 0 <= s["k_defect"] <= 1e-10 * scale
        and 0 <= s["omega_defect"] <= 1e-10 * omega_scale,
        "Excessive reported scalar defect",
    )
    eddy = s["work"] - s["molecular"]
    tolerance = rel * max(s["work"], s["molecular"], s["uncapped"])
    _require(
        eddy >= -tolerance and s["produced"] <= (1 + rel) * s["uncapped"],
        "Invalid bulk work or production limiter",
    )
    if config["matched"]:
        _require(
            abs(eddy - s["uncapped"]) <= tolerance,
            "Mismatch between eddy work and matched strain production",
        )
    if config["k_inf"] == 0:
        _require(
            scale == 0 and s["uncapped"] == 0 and abs(eddy) <= tolerance,
            "Nonzero turbulence from a zero-k start",
        )


def _snapshot(first, rows, config, header):
    start = len(_CONFIG)
    width = start + len(_STATS)
    stats = {
        k: int(v) if k in ("steps", "retries") else _number(v)
        for k, v in zip(_STATS, first[start:width], strict=True)
    }
    columns = []
    for x in range(config["nx"]):
        column = []
        for y in range(config["ny"]):
            row = first if x == y == 0 else next(rows, None)
            _require(row is not None, "Incomplete plate snapshot")
            _require(len(row) == len(header), "Unexpected plate CSV row length")
            _require(
                row[:width] == first[:width]
                and (header == _HEADER or row[-1] == first[-1]),
                "Inconsistent snapshot metadata",
            )
            _require(
                (int(row[width]), int(row[width + 1])) == (x, y),
                "Missing, duplicated or misplaced plate cell",
            )
            cell = Cell(*map(_number, row[width + 2 : len(_HEADER)]))
            _require(cell.k >= 0 and cell.omega > 0, "Invalid turbulence field")
            column.append(cell)
        columns.append(tuple(column))
    return Snapshot(stats, tuple(columns))


def _read(rows, path, expected_samples):
    header = next(rows, None)
    _require(header in (_HEADER, _HEADER + ["matched"]), "Unexpected plate CSV header")
    samples = []
    config = None
    for first in rows:
        _require(len(first) == len(header), "Unexpected plate CSV row length")
        current = _config(
            first[: len(_CONFIG)], header != _HEADER and _boolean(first[-1])
        )
        if config is None:
            config = current
        _require(current == config, "Plate configuration changed")
        snapshot = _snapshot(first, rows, config, header)
        _validate(
            config, snapshot, samples[-1].stats if samples else None, len(samples) + 1
        )
        samples.append(snapshot)
    _require(samples, "Missing plate snapshot")
    _require(
        expected_samples is None or len(samples) == expected_samples,
        "Unexpected plate sample count",
    )
    return Run(path.stem, config, tuple(samples))


def read(path, expected_samples=None):
    """Read complete half-second snapshots and verify reported scalar budgets."""
    path = Path(path)
    with path.open(encoding="utf-8", newline="") as stream:
        rows = csv.reader(stream, strict=True)
        try:
            return _read(rows, path, expected_samples)
        except (ValueError, csv.Error, ArithmeticError) as exc:
            raise ValueError(f"{path.name} at line {rows.line_num}: {exc}") from exc


def section(column, dy, re):
    # Integrate over the full height with U_inf = 1. Keep any negative
    # contribution from overshooting the reference speed.
    theta = dy * math.fsum(c.u * (1 - c.u) for c in column)
    displacement = dy * math.fsum(1 - c.u for c in column)
    delta = None
    if column[-1].u >= 0.99:
        # Use the final crossing, so all samples beyond it satisfy U >= 0.99.
        i = next((i for i in reversed(range(len(column))) if column[i].u < 0.99), -1)
        a = column[i].u if i >= 0 else 0
        lo = (i + 0.5) * dy if i >= 0 else 0
        delta = lo + (0.99 - a) / (column[i + 1].u - a) * ((i + 1.5) * dy - lo)
    return dict(
        re_theta=theta * re,
        h12=displacement / theta if theta > 0 else None,
        cf=4 * column[0].u / (re * dy),
        u_top=column[-1].u,
        u_peak=max(c.u for c in column),
        p_top=column[-1].p,
        edge_reached=delta is not None,
        delta99=delta,
    )


def crossings_at(values, target):
    # Each exact sample appears once, including every knot on a plateau.
    for i, a in enumerate(values):
        if a == target:
            yield i, i, 0.0
        elif i + 1 < len(values):
            b = values[i + 1]
            if min(a, b) < target < max(a, b):
                yield i, i + 1, (target - a) / (b - a)


def _relative(rows):
    ref = math.hypot(*(r["u_ref"] for r in rows))
    return 100 * math.hypot(*(r["u_error"] for r in rows)) / ref if ref else None


def _compare(snapshot, shared, station, match, dy):
    low, high, fraction = match
    nx, re = shared["nx"], shared["re_l"]
    x = (low + 0.5 + fraction) / nx
    col = tuple(
        Cell(*(a + fraction * (b - a) for a, b in zip(c, d, strict=True)))
        for c, d in zip(snapshot.columns[low], snapshot.columns[high], strict=True)
    )
    local = section(col, dy, re)
    sampled = local.pop("re_theta")
    r = math.sqrt(station.cf / 2)
    plus = re * r
    delta_ref = station.re_tau / plus
    rows = []
    near = []
    for j, cell in enumerate(col):
        lo = j * dy * plus
        hi = (j + 1) * dy * plus
        if hi > station.re_tau:
            break
        mid = (lo + hi) / 2
        u_ref = r * station.slab(lo, hi)
        row = dict(
            **shared,
            x=x,
            y_index=j,
            y=(j + 0.5) * dy,
            y_plus_ref=mid,
            y_over_delta99_ref=mid / station.re_tau,
            u=cell.u,
            u_ref=u_ref,
            u_error=cell.u - u_ref,
            k=cell.k,
            omega=cell.omega,
            p=cell.p,
        )
        rows.append(row)
        if hi <= 30.0:
            near.append(row)
    # Apply the endpoint wall stencil to the DNS slab itself. The two
    # signed terms add to cf_bias_pct, with a common DNS denominator.
    cf_slab = 4 * rows[0]["u_ref"] / (re * dy) if rows else None
    summary = dict(
        **shared,
        x=x,
        re_x=re * x,
        x_left=(low + 0.5) / nx,
        x_right=(high + 0.5) / nx,
        re_theta_sampled=sampled,
        **local,
        cf_ref=station.cf,
        cf_bias_pct=100 * (local["cf"] / station.cf - 1),
        cf_slab=cf_slab,
        cf_sampling_pct=100 * (cf_slab / station.cf - 1) if rows else None,
        cf_field_pct=100 * (local["cf"] - cf_slab) / station.cf if rows else None,
        delta99_ref=delta_ref,
        h12_ref=station.h12,
        cells=len(rows),
        near_cells=len(near),
        y_plus_first=rows[0]["y_plus_ref"] if rows else None,
        y_plus_last=rows[-1]["y_plus_ref"] if rows else None,
        coverage=len(rows) * dy / delta_ref,
        u_rms=math.sqrt(fmean(r["u_error"] ** 2 for r in rows)) if rows else None,
        u_relative_pct=_relative(rows),
        near_u_relative_pct=_relative(near),
    )
    return summary, rows


_COMMON = ["case", *_CONFIG, "matched", "time"]
_LOCAL = "h12 cf u_top u_peak p_top edge_reached delta99".split()
_MATCH = "re_theta crossing crossings x".split()
_FIELDS = {
    "history": _STATS[1:]
    + (
        "interval_steps k_balance eddy_work re_theta_min re_theta_max "
        "re_theta_decreases u_top_min u_top_max u_peak station_count crossings"
    ).split(),
    "streamwise": ["x_index", "x", "re_x", "re_theta", *_LOCAL],
    "stations": _MATCH
    + "re_x x_left x_right re_theta_sampled".split()
    + _LOCAL
    + (
        "cf_ref cf_bias_pct cf_slab cf_sampling_pct cf_field_pct "
        "delta99_ref h12_ref cells near_cells y_plus_first y_plus_last "
        "coverage u_rms u_relative_pct near_u_relative_pct"
    ).split(),
    "profiles": _MATCH
    + "y_index y y_plus_ref y_over_delta99_ref u u_ref u_error k omega p".split(),
}


def tables(run, dns):
    """Return four sets of rows, retaining every matched crossing in each snapshot."""
    results = {key: [] for key in _FIELDS}
    config = run.config
    dy = config["height"] / config["ny"]
    previous_steps = 0
    for snapshot in run.samples:
        s = snapshot.stats
        shared = dict(case=run.case, **config, time=s["time"])
        sections = []
        for i, col in enumerate(snapshot.columns):
            x = (i + 0.5) / config["nx"]
            sections.append(
                dict(
                    **shared,
                    x_index=i,
                    x=x,
                    re_x=x * config["re_l"],
                    **section(col, dy, config["re_l"]),
                )
            )
        results["streamwise"].extend(sections)
        theta = [r["re_theta"] for r in sections]
        top = [r["u_top"] for r in sections]
        count = hits = 0
        for station in dns if config["k_inf"] else ():
            crossings = list(crossings_at(theta, station.re_theta))
            count += bool(crossings)
            hits += len(crossings)
            for n, match in enumerate(crossings, 1):
                key = dict(
                    **shared,
                    re_theta=station.re_theta,
                    crossing=n,
                    crossings=len(crossings),
                )
                summary, rows = _compare(snapshot, key, station, match, dy)
                results["stations"].append(summary)
                results["profiles"].extend(rows)
        results["history"].append(
            dict(
                case=run.case,
                **config,
                **s,
                interval_steps=s["steps"] - previous_steps,
                k_balance=_balance(s),
                eddy_work=s["work"] - s["molecular"],
                re_theta_min=min(theta),
                re_theta_max=max(theta),
                re_theta_decreases=sum(b < a for a, b in zip(theta, theta[1:])),
                u_top_min=min(top),
                u_top_max=max(top),
                u_peak=max(r["u_peak"] for r in sections),
                station_count=count,
                crossings=hits,
            )
        )
        previous_steps = s["steps"]
    for name, entries in results.items():
        _require(
            all(
                math.isfinite(value)
                for entry in entries
                for value in entry.values()
                if isinstance(value, float)
            ),
            f"Nonfinite result in {name}",
        )
    return results


def report(paths, dns, output, expected_samples=None):
    """Check complete inputs before writing or regenerating the four tables."""
    output = Path(output)
    paths = list(map(Path, paths))
    _require(
        paths and len({p.stem for p in paths}) == len(paths),
        "Expected unique case names",
    )
    targets = {key: output / (key + ".csv") for key in _FIELDS}
    for path in targets.values():
        _require(
            not path.is_symlink()
            and (not path.exists() or (path.is_file() and path.stat().st_nlink == 1)),
            f"Expected an independent report file: {path.name}",
        )
    _require(
        not {p.resolve() for p in paths}.intersection(
            p.resolve() for p in targets.values()
        ),
        "Output would overwrite an input case",
    )
    all_rows = {key: [] for key in _FIELDS}
    for path in paths:
        results = tables(read(path, expected_samples), dns)
        for key, rows in results.items():
            all_rows[key].extend(rows)
    output.mkdir(parents=True, exist_ok=True)
    for key, path in targets.items():
        with path.open("w", newline="", encoding="utf8") as stream:
            writer = csv.DictWriter(stream, _COMMON + _FIELDS[key], lineterminator="\n")
            writer.writeheader()
            writer.writerows(all_rows[key])
    return all_rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("dns", type=Path)
    parser.add_argument("cases", nargs="+", type=Path)
    parser.add_argument(
        "--samples", type=int, help="Require this many snapshots per case"
    )
    args = parser.parse_args()
    try:
        report(args.cases, plate_reference.load(args.dns), args.output, args.samples)
    except (ValueError, OSError, ArithmeticError, csv.Error) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
