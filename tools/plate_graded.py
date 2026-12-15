"""Offline inlet and downstream checks for the experimental layered plate.

Feed uses only the first KTH DNS velocity and dissipation tables. Compare
uses the pinned velocity profiles, with two estimated distances per station.
U_inf, density and the reference length are one in SI units.
"""

import argparse
import csv
from itertools import pairwise
import math
from pathlib import Path
import sys

import plate_balances as audit
from plate_compare import Cell, crossings_at
from plate_developing import thickness_match
import plate_feed
import plate_stations

_FEED = "ny height re_l j lo hi u v_high k omega".split()
_CASE = "nx ny length re_l time".split()
_RESULT = _CASE + "i j lo hi u v k omega p".split()


def snapshot(path):
    """Read one complete span-averaged field on a common Y face grid."""
    columns, faces = [], [0.0]
    for index, row in enumerate(audit.rows(path, _RESULT)):
        if not index:
            config = {key: row[key] for key in _CASE}
            nx, ny = config["nx"], config["ny"]
            if (
                not (4 <= nx <= 256 and 4 <= ny <= 256)
                or not plate_feed._positive(config["length"] / nx)
                or not plate_feed._positive(config["re_l"])
                or not plate_feed._positive(1 / config["re_l"])
                or not plate_feed._positive(config["time"])
            ):
                raise ValueError(f"{path}: invalid case parameters")
        i, j = divmod(index, ny)
        if (
            i >= nx
            or (row["i"], row["j"]) != (i, j)
            or any(row[key] != config[key] for key in _CASE)
            or row["k"] < 0
            or not plate_feed._positive(row["omega"])
        ):
            raise ValueError(f"{path}: invalid field at {i}, {j}")
        if i == 0:
            faces.append(row["hi"])
        if (
            row["lo"] != faces[j]
            or row["hi"] != faces[j + 1]
            or not plate_feed._positive(0.5 * (row["hi"] - row["lo"]))
        ):
            raise ValueError(f"{path}: invalid layer bounds at {i}, {j}")
        if j == 0:
            columns.append([])
        columns[i].append(Cell(*(row[name] for name in Cell._fields)))
    if not columns or len(columns) != nx or len(columns[-1]) != ny:
        raise ValueError(f"{path}: incomplete final field")
    return config, faces, columns


def reference(station, faces, re):
    """Use DNS means of U and k and paired MAC face averages of V."""
    p = station.profile
    friction = math.sqrt(p.cf / 2)
    plus = [y * re * friction for y in faces]
    if not p.re_tau <= plus[-1] <= p.y_plus[-1]:
        raise ValueError(
            "Grid height must cover the layer and stay inside the DNS data"
        )
    cells = [
        Cell(
            friction * p.slab(a, b),
            0.5 * (station.v_at(a) + station.v_at(b)),
            station.k_slab(a, b),
            None,
            None,
        )
        for a, b in pairwise(plus)
    ]
    return cells, plus


def section(column, widths, re):
    # Use the full finite height, retaining deficits of either sign.
    theta = math.fsum(
        h * cell.u * (1 - cell.u) for h, cell in zip(widths, column, strict=True)
    )
    displacement = math.fsum(
        h * (1 - cell.u) for h, cell in zip(widths, column, strict=True)
    )
    result = dict(
        re_theta=re * theta,
        cf=4 * column[0].u / (re * widths[0]),
        h12=displacement / theta if theta > 0 else None,
        u_peak=max(c.u for c in column),
        u_top=column[-1].u,
        p_top=column[-1].p,
    )
    if any(v is not None and not math.isfinite(v) for v in result.values()):
        raise ValueError("Nonfinite plate section diagnostic")
    return result


def _rms(column, truth, widths, name):
    """Relative L2 error for the slabs selected by centre position."""
    pairs = [
        (math.sqrt(h) * getattr(c, name), math.sqrt(h) * getattr(r, name))
        for c, r, h in zip(column, truth, widths, strict=True)
    ]
    norm = math.hypot(*(b for _, b in pairs))
    if not norm:
        raise ValueError(f"Zero DNS norm for {name}")
    return 100 * math.hypot(*(a - b for a, b in pairs)) / norm


def _score(key, station, faces, widths, columns, sections, re_in):
    re = key["re_l"]
    p = station.profile
    truth, plus = reference(station, faces, re)
    count = sum(0.5 * (a + b) <= p.re_tau for a, b in pairwise(plus))
    if not count:
        raise ValueError("No grid centres inside the DNS boundary layer")
    ref = section(truth, widths, re)
    growth = ref["re_theta"] - re_in
    if growth <= 0:
        raise ValueError("Expected positive sampled DNS layer growth")
    match = thickness_match(sections, ref["re_theta"], p.cf)
    coordinates = [s["x"] for s in sections]
    for method, offset in (("edge", station.rex), ("momentum", station.rex_cf)):
        x = offset / re
        pair = next(crossings_at(coordinates, x), None)
        if pair is None:
            raise ValueError(
                f"{key['case']}: {method} position x={x} outside cell centres"
            )
        i, j, f = pair
        # Interpolate the fields before evaluating nonlinear diagnostics.
        column = [
            Cell(*(a + f * (b - a) for a, b in zip(left, right, strict=True)))
            for left, right in zip(columns[i], columns[j], strict=True)
        ]
        local = section(column, widths, re)
        result = dict(
            key,
            method=method,
            x=x,
            re_theta_dns=p.re_theta,
            re_theta_ref=ref["re_theta"],
            re_theta_in=re_in,
            growth_bias_pct=100 * (local["re_theta"] - ref["re_theta"]) / growth,
            cf_dns=p.cf,
            cf_ref=ref["cf"],
            cf_bias_pct=100 * (local["cf"] / p.cf - 1),
            cf_sampling_pct=100 * (ref["cf"] / p.cf - 1),
            cf_field_pct=100 * (local["cf"] - ref["cf"]) / p.cf,
            y_plus=0.5 * plus[1],
            cells=count,
            **local,
            **match,
        )
        for name in ("u", "k", "v"):
            result[name + "_rms_pct"] = _rms(
                column[:count], truth[:count], widths[:count], name
            )
        if any(isinstance(v, float) and not math.isfinite(v) for v in result.values()):
            raise ValueError(f"{key['case']}: nonfinite station diagnostic")
        yield result


def compare(path, stations):
    """Return both distance estimates at each of the first two downstream stations."""
    if len(stations) < 3:
        raise ValueError("Expected the inlet and two downstream DNS stations")
    config, faces, columns = snapshot(path)
    re = config["re_l"]
    widths = [hi - lo for lo, hi in pairwise(faces)]
    dx = config["length"] / config["nx"]
    key = dict(case=str(path), **config, height=faces[-1], h0_m=widths[0])
    inlet, _ = reference(stations[0], faces, re)
    re_in = section(inlet, widths, re)["re_theta"]
    sections = [
        dict(x=(i + 0.5) * dx, **section(column, widths, re))
        for i, column in enumerate(columns)
    ]
    return [
        row
        for n, station in enumerate(stations[1:3], 1)
        for row in _score(
            dict(key, station=n), station, faces, widths, columns, sections, re_in
        )
    ]


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    commands = parser.add_subparsers(dest="command", required=True)
    feed = commands.add_parser("feed", help="write a graded inlet profile")
    feed.add_argument("directory", type=Path)
    feed.add_argument("ny", type=int)
    feed.add_argument("height", type=float)
    feed.add_argument("re_l", type=float)
    feed.add_argument("growth", type=float)
    check = commands.add_parser("compare", help="score final fields at two stations")
    check.add_argument("directory", type=Path)
    check.add_argument("results", type=Path, nargs="+")
    args = parser.parse_args()
    try:
        if args.command == "feed":
            rows = plate_feed.layers(
                plate_feed.load(args.directory),
                args.ny,
                args.height,
                args.re_l,
                args.growth,
            )
            writer = csv.writer(sys.stdout, lineterminator="\n")
            writer.writerow(_FEED)
            writer.writerows(rows)
        else:
            stations = plate_stations.load(args.directory)
            scores = [row for path in args.results for row in compare(path, stations)]
            summary = csv.DictWriter(
                sys.stdout, fieldnames=list(scores[0]), lineterminator="\n"
            )
            summary.writeheader()
            summary.writerows(scores)
    except (OSError, ValueError, ArithmeticError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
