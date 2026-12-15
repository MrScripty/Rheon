"""Check developing SST runs against downstream KTH profiles, offline.

Compare fixed estimated distances and matched finite-height momentum
thickness separately. No reference data from downstream enter the solver.
"""

import argparse
import csv
import math
from pathlib import Path

import plate_balances as audit
from plate_compare import Cell, crossings_at, section
import plate_feed
import plate_faces
import plate_stations


def check_inlet(feed, config, layers):
    """Recreate every prescribed value using only the first DNS station."""
    mode = config["mode"]
    reference = plate_feed.profile(feed, config["ny"], config["height"], config["re_l"])
    for row, (_, _, _, j, u, v, k, omega) in zip(layers, reference, strict=True):
        expected = dict(
            u=u,
            v_high=0.0 if mode == "normal" else v,
            k_initial=0.00015 if mode == "flush" else k,
            omega_initial=100.0 if mode == "flush" else omega,
            k_in=0.00015 if mode == "flat" else k * config["k_scale"],
            omega_in=100.0 if mode == "flat" else omega * config["omega_scale"],
        )
        for name, value in expected.items():
            if not math.isclose(row[name], value, rel_tol=1e-13):
                raise ValueError(f"Inlet layer {j} differs from the prescribed {name}")


def snapshots(path, history):
    fields = audit.rows(path, "step time i j u v k omega p".split())
    for sample in history:
        nx, ny = sample["nx"], sample["ny"]
        columns = []
        for i in range(nx):
            column = []
            for j in range(ny):
                r = next(fields, None)
                if (
                    r is None
                    or (r["step"], r["time"], r["i"], r["j"])
                    != (sample["step"], sample["time"], i, j)
                    or r["k"] < 0
                    or r["omega"] <= 0
                ):
                    raise ValueError(f"{path}: missing or invalid field at {i}, {j}")
                column.append(Cell(*(r[k] for k in Cell._fields)))
            columns.append(column)
        for q in ("k", "omega"):
            mean = math.fsum(getattr(c, q) for col in columns for c in col) / (nx * ny)
            if not math.isclose(mean, sample[q + "_after"], rel_tol=1e-11):
                raise ValueError(f"{path}: {q} differs from the step history")
        yield sample, columns
    if next(fields, None) is not None:
        raise ValueError(f"{path}: unexpected trailing samples")


def reference_column(station, ny, dy, re):
    p = station.profile
    scale = math.sqrt(p.cf / 2)
    delta = dy * re * scale
    cells = []
    for j in range(ny):
        a, b = j * delta, (j + 1) * delta
        cells.append(
            Cell(
                scale * p.slab(a, b),
                0.5 * (station.v_at(a) + station.v_at(b)),
                station.k_slab(a, b),
                None,
                None,
            )
        )
    return cells, delta


def thickness_match(sections, target, cf_dns):
    """Interpolate scalar diagnostics only at an unambiguous crossing."""
    hits = list(crossings_at([s["re_theta"] for s in sections], target))
    x = cf = bias = None
    if len(hits) == 1:
        a, b, f = hits[0]
        x, cf = (
            sections[a][k] + f * (sections[b][k] - sections[a][k]) for k in ("x", "cf")
        )
        bias = 100 * (cf / cf_dns - 1)
    return dict(match_count=len(hits), match_x=x, match_cf=cf, match_cf_bias_pct=bias)


def relative_rms(rows, name):
    truth = name + "_ref"
    norm = math.hypot(*(r[truth] for r in rows))
    if norm:
        return 100 * math.hypot(*(r[name] - r[truth] for r in rows)) / norm
    return None


def compare(shared, station, columns, sections, re_in, dy, re):
    """Interpolate the solver fields to x before forming the integrals."""
    p = station.profile
    refs, delta = reference_column(station, len(columns[0]), dy, re)
    ref = section(refs, dy, re)
    target = ref["re_theta"]
    match = thickness_match(sections, target, p.cf)
    for method, offset in (("edge", station.rex), ("momentum", station.rex_cf)):
        x = offset / re
        hit = next(crossings_at([s["x"] for s in sections], x), None)
        if hit is None:
            continue
        i, k, f = hit
        key = dict(shared, method=method)
        rows, column = [], []
        for j, (a, b, truth) in enumerate(
            zip(columns[i], columns[k], refs, strict=True)
        ):
            cell = Cell(*(u + f * (v - u) for u, v in zip(a, b, strict=True)))
            column.append(cell)
            rows.append(
                dict(
                    key,
                    j=j,
                    y=(j + 0.5) * dy,
                    y_plus=(j + 0.5) * delta,
                    u_ref=truth.u,
                    u=cell.u,
                    v_ref=truth.v,
                    v=cell.v,
                    k_ref=truth.k,
                    k=cell.k,
                )
            )
        resolved = [r for r in rows if r["y_plus"] <= p.re_tau]
        if not resolved or rows[-1]["y_plus"] + delta / 2 < p.re_tau:
            raise ValueError("Reference layer does not fit this grid")
        local = section(column, dy, re)
        growth = target - re_in
        if growth <= 0:
            raise ValueError("Expected positive sampled DNS layer growth")
        summary = dict(
            key,
            x=x,
            re_theta_dns=p.re_theta,
            re_theta_ref=target,
            re_theta_in=re_in,
            cf_dns=p.cf,
            cf_ref=ref["cf"],
            cf_bias_pct=100 * (local["cf"] / p.cf - 1),
            cf_sampling_pct=100 * (ref["cf"] / p.cf - 1),
            cf_field_pct=100 * (local["cf"] - ref["cf"]) / p.cf,
            growth_bias_pct=100 * (local["re_theta"] - target) / growth,
            y_plus=delta / 2,
            cells=len(resolved),
            **local,
            **match,
        )
        for name in ("u", "k", "v"):
            summary[name + "_rms_pct"] = relative_rms(resolved, name)
        yield summary, rows


def top_velocity_variation(faces):
    """RMS of adjacent top face V differences in the common central strip."""
    speeds = [
        r["v_top"]
        for r in faces
        if r["x_mid"] is not None and 0.25 <= r["x_mid"] <= 0.75
    ]
    if len(speeds) < 2:
        return None
    return math.hypot(*(a - b for a, b in zip(speeds, speeds[1:]))) / math.sqrt(
        len(speeds) - 1
    )


def analyse(directory, feed, stations):
    config, layers = audit.inlet(directory)
    check_inlet(feed, config, layers)
    history = audit.read(directory)
    re = config["re_l"]
    dy, dx = config["height"] / config["ny"], config["length"] / config["nx"]
    re_in = re * dy * math.fsum(r["u"] * (1 - r["u"]) for r in layers)
    data = dict(history=history, streamwise=[], stations=[], profiles=[], faces=[])
    for sample, columns in snapshots(directory / "fields.csv", history):
        key = {k: sample[k] for k in ("case", "step", "time")}
        faces = plate_faces.faces(layers, sample, columns)
        data["faces"].extend(faces)
        sample.update(
            top_face_v_jump_rms=top_velocity_variation(faces),
            outlet_u_first=faces[-1]["u_first"],
            outlet_backflow_m3_s=faces[-1]["outlet_backflow_m3_s"],
        )
        sections = [
            dict(key, i=i, x=(i + 0.5) * dx, v_top=c[-1].v, **section(c, dy, re))
            for i, c in enumerate(columns)
        ]
        data["streamwise"].extend(sections)
        for n, station in enumerate(stations[1:], 1):
            if min(station.rex, station.rex_cf) / re > sections[-1]["x"]:
                break
            for result, rows in compare(
                dict(key, station=n), station, columns, sections, re_in, dy, re
            ):
                data["stations"].append(result)
                data["profiles"].extend(rows)
    if not data["stations"]:
        raise ValueError(f"{directory}: no downstream DNS station within the grid")
    return data


def save(output, directories, feed, stations):
    if not directories or len({d.name for d in directories}) != len(directories):
        raise ValueError("Expected distinct case names")
    data = {}
    for directory in directories:
        for name, rows in analyse(directory, feed, stations).items():
            data.setdefault(name, []).extend(rows)
    output.mkdir()
    for name, rows in data.items():
        with (output / (name + ".csv")).open("x", newline="") as dest:
            writer = csv.DictWriter(dest, fieldnames=list(rows[0]), lineterminator="\n")
            writer.writeheader()
            writer.writerows(rows)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("inlet", type=Path)
    parser.add_argument("dns", type=Path)
    parser.add_argument("cases", type=Path, nargs="+")
    args = parser.parse_args()
    try:
        save(
            args.output,
            args.cases,
            plate_feed.load(args.inlet),
            plate_stations.load(args.dns),
        )
    except (ValueError, OSError, ArithmeticError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
