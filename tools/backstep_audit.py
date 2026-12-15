"""Audit completed voxel_sst_backstep runs and print one CSV row per case.

Opening rates are signed along +X except inlet_outward and backflow magnitude.
Loads act on walls. The k and omega terms are changes of wet-volume means
per accepted interval. This checks numerical consistency only. Both
the reported divergence and momentum closure require the full
staggered solution and cannot be reconstructed from the averaged snapshots.
"""

import argparse
from collections import defaultdict
from contextlib import ExitStack
import csv
from math import fsum, isfinite
from pathlib import Path
import sys

import backstep_transient as transient

SCALARS = {"k": 1e-6, "omega": 10.0}  # Lower region and pressure reservoir
TERMS = "before after in out wall gain sink cross defect panel imposed".split()
HEADERS = {
    "inlet": "n j u v_high k omega".split(),
    "fields": transient.FIELDS.split(","),
    "walls": transient.WALLS.split(","),
    "steps": (
        "step time dt attempts div_max courant imposed inlet outlet backflow "
        "pressure_x pressure_y shear_x shear_y closure_x closure_y closure_z "
        "inlet_outward panel_pressure_x panel_pressure_y panel_shear_x panel_shear_y "
        "floor_pressure_y roof_pressure_y floor_shear_x roof_shear_x "
        "work molecular uncapped work_residual"
    ).split()
    + [f"{q}_{key}" for q in SCALARS for key in TERMS],
}
INTEGERS = set("n step attempts i j".split())


def read(stream, name):
    header = HEADERS[name]

    def lines():
        for line in stream:
            # The Rust writer terminates every output row. A partial final
            # number may still be parseable. The copied inlet is user input.
            if name != "inlet" and not line.endswith("\n"):
                raise ValueError(f"truncated {name}.csv")
            yield line

    rows = csv.reader(lines(), strict=True)
    if next(rows, None) != header:
        raise ValueError(f"invalid {name}.csv header")
    for values in rows:
        try:
            row = {}
            for key, value in zip(header, values, strict=True):
                if key == "wall":
                    row[key] = value
                elif key in INTEGERS:
                    row[key] = int(value)
                else:
                    row[key] = float(value)
                    if not isfinite(row[key]):
                        raise ValueError(f"nonfinite {key}")
            yield row
        except ValueError as exc:
            raise ValueError(f"{name}.csv row {rows.line_num}: {exc}") from exc


def required(rows, name):
    row = next(rows, None)
    if row is None:
        raise ValueError(f"truncated {name}.csv")
    return row


def inlet(rows, m, volume):
    n = m.n
    layers = []
    for j in range(n, 9 * n):
        r = required(rows, "inlet")
        if (
            (r["n"], r["j"]) != (n, j)
            or min(r["u"], r["k"]) < 0
            or r["omega"] <= 0
            or (j == 9 * n - 1 and r["v_high"] != 0)
        ):
            raise ValueError(f"invalid inlet at layer {j}")
        layers.append(r)
    rate = fsum(r["u"] for r in layers) / n
    if next(rows, None) is not None or rate <= 0:
        raise ValueError("invalid inlet extent or flux")
    scalar_rate = {q: fsum(r["u"] * r[q] for r in layers) / n for q in SCALARS}
    initial = {
        q: (
            (4 + m.downstream_h) * fsum(r[q] for r in layers) / n
            + m.downstream_h * lower
        )
        / volume
        for q, lower in SCALARS.items()
    }
    return rate, scalar_rate, initial


def compare(peaks, key, actual, expected, allowance=0.0):
    """Record peak absolute differences, using the driver's agreement bound."""
    error = abs(actual - expected)
    if not isfinite(error) or error > allowance + 1e-10 * (1 + abs(expected)):
        raise ValueError(f"{key} failed, got {actual}, expected {expected}")
    peaks[key] = max(peaks.get(key, 0.0), error)


def balances(r, peaks, rate, scalar_rate, previous, volume):
    if not (0 <= r["div_max"] <= 1e-7 and 0 <= r["courant"] <= 0.95):
        raise ValueError("invalid divergence or SST Courant number")
    if r["backflow"] < 0:
        raise ValueError("negative backflow magnitude")
    for key in ("imposed", "inlet", "outlet"):
        compare(peaks, "max_flux_error_m3_s", r[key], rate)
    compare(peaks, "max_flux_error_m3_s", r["inlet_outward"], -r["inlet"])
    compare(peaks, "max_flux_error_m3_s", r["outlet"], r["inlet"])
    for axis in "xyz":
        compare(peaks, "max_closure_ns", r[f"closure_{axis}"], 0)
    for name in ("pressure_x", "pressure_y", "shear_x", "shear_y"):
        compare(peaks, "max_force_error_n", r[f"panel_{name}"], r[name])
    work = r["work"] - r["molecular"] - r["uncapped"]
    if min(r["work"], r["molecular"], r["uncapped"]) < 0 or work != r["work_residual"]:
        raise ValueError("invalid strain work or residual")
    compare(peaks, "max_work_error_m2_s2", work, 0)
    if r["k_cross"] != 0 or r["k_wall"] > 0 or r["k_gain"] > r["uncapped"] + 1e-10:
        raise ValueError("invalid k source")
    for q, reservoir in SCALARS.items():
        s = {term: r[f"{q}_{term}"] for term in TERMS}
        if (
            min(
                s[k] for k in ("before", "after", "gain", "sink", "in", "out", "defect")
            )
            < 0
        ):
            raise ValueError(f"negative {q} magnitude")
        if q == "omega" and s["after"] == 0:
            raise ValueError("zero omega")
        compare(peaks, f"max_{q}_mean_error", s["before"], previous[q])
        previous[q] = s["after"]
        expected = r["dt"] * (scalar_rate[q] + r["backflow"] * reservoir) / volume
        for key in ("in", "imposed"):
            compare(peaks, f"max_{q}_in_error", s[key], expected)
        compare(peaks, f"max_{q}_wall_error", s["panel"], s["wall"])
        defect = abs(
            s["after"]
            - s["before"]
            - s["gain"]
            + s["sink"]
            - s["cross"]
            - s["wall"]
            - s["in"]
            + s["out"]
        )
        if defect != s["defect"]:
            raise ValueError(f"inconsistent {q} defect")
        compare(peaks, f"max_{q}_defect", defect, 0)


def snapshot(m, step, fields, walls, peaks, volume):
    def clock(row):
        if (row["step"], row["time"]) != (step["step"], step["time"]):
            raise ValueError("unexpected snapshot clock")

    cells = {}
    for i in range(m.nx):
        for j in range(m.n if i < m.lip else 0, 9 * m.n):
            r = required(fields, "fields")
            clock(r)
            if (r["i"], r["j"]) != (i, j):
                raise ValueError(f"expected wet cell {i},{j}")
            transient.check_position((r["x"], r["y"]), m.x(i), (j + 0.5) / m.n)
            if r["k"] < 0 or r["omega"] <= 0:
                raise ValueError("invalid snapshot turbulence")
            cells[i, j] = r
    for q in SCALARS:
        mean = fsum(r[q] for r in cells.values()) / len(cells)
        compare(peaks, f"max_{q}_mean_error", mean, step[f"{q}_after"])

    # The step pressure force uses the surface extrapolation. Exterior
    # pressure impulses use the first cell, with opposite signs on the two walls.
    totals = defaultdict(float)
    flux = {q: 0.0 for q in SCALARS}
    panels = transient.wall_positions(m)
    count = len(panels)
    for _ in range(count):
        r = required(walls, "walls")
        clock(r)
        wall, i, j = r["wall"], r["i"], r["j"]
        point = panels.pop((wall, i, j), None)
        if point is None:
            raise ValueError("unexpected or duplicate wall panel")
        transient.check_position((r["x"], r["y"]), *point)
        area = 1 / (m.n if wall == "riser" else m.x_per_h)  # one metre of span
        prefix = "" if wall in ("plateau", "riser") else f"{wall}_"
        normal, tangent = ("x", "y") if wall == "riser" else ("y", "x")
        if r[f"shear_{normal}"] != 0 or r["k_flux"] > 0:
            raise ValueError("invalid wall normal shear or k flux")
        y = j - 1 if wall == "roof" else j
        neighbor = (
            (i + 1, y) if wall == "riser" else (i, y - 1 if wall == "roof" else y + 1)
        )
        near = cells[i, y]["p"]
        far = cells.get(neighbor, cells[i, y])["p"]
        compare(peaks, "max_pressure_error_pa", r["p_cell"], near)
        compare(peaks, "max_pressure_error_pa", r["p"], near + 0.5 * (near - far))
        pressure = r["p_cell"] if prefix else r["p"]
        totals[f"{prefix}pressure_{normal}"] += area * (
            pressure if wall == "roof" else -pressure
        )
        totals[f"{prefix}shear_{tangent}"] += area * r[f"shear_{tangent}"]
        for q in SCALARS:
            flux[q] += area * r[f"{q}_flux"]
    for name, force in totals.items():
        compare(peaks, "max_force_error_n", force, step[name])
    for q in SCALARS:
        compare(
            peaks,
            f"max_{q}_wall_error",
            flux[q] * step["dt"] / volume,
            step[f"{q}_wall"],
        )
    # Cell-centred u averages adjacent face velocities. With impermeable
    # walls and a periodic span, accumulated divergence bounds either
    # section's flux departure from the prescribed inflow.
    for i in range(m.nx):
        column = range(m.n if i < m.lip else 0, 9 * m.n)
        measured = fsum(cells[i, j]["u"] for j in column) / m.n
        compare(
            peaks,
            "max_profile_flux_error_m3_s",
            measured,
            step["imposed"],
            allowance=volume * step["div_max"],
        )
    return len(cells), count


def audit(directory):
    with ExitStack() as files:
        streams = {}
        for name in HEADERS:
            stream = files.enter_context((directory / f"{name}.csv").open(newline=""))
            streams[name] = read(stream, name)
        m = transient.metadata(directory)
        volume = 32 + 9 * m.downstream_h
        rate, scalar_rate, previous = inlet(streams["inlet"], m, volume)
        summary = dict(
            case=directory.name,
            **{
                k: getattr(m, k)
                for k in ("x_per_h", "n", "downstream_h", "mode", "backend", "samples")
            },
        )
        summary.update(
            steps=0,
            retries=0,
            field_rows=0,
            wall_rows=0,
            imposed_m3_s=rate,
            backflow_m3=0.0,
            dt_min_s=m.dt_max,
        )
        time = 0.0
        sample = 1
        peaks = {}
        for i, r in enumerate(streams["steps"], start=1):
            if (
                r["step"] != i
                or r["attempts"] < 1
                or not 0 < r["dt"] <= m.dt_max
                or r["time"] != time + r["dt"]
                or not time < r["time"] <= sample
                or sample > m.samples
            ):
                raise ValueError(f"invalid chronology at step {i}")
            time = r["time"]
            summary["steps"] = i
            summary["retries"] += r["attempts"] - 1
            summary["dt_min_s"] = min(summary["dt_min_s"], r["dt"])
            summary["backflow_m3"] += r["backflow"] * r["dt"]
            for key, column in (
                ("max_attempts", "attempts"),
                ("dt_max_s", "dt"),
                ("max_div_s_inv", "div_max"),
                ("max_courant", "courant"),
                ("max_backflow_m3_s", "backflow"),
            ):
                peaks[key] = max(peaks.get(key, 0), r[column])
            try:
                balances(r, peaks, rate, scalar_rate, previous, volume)
                if time == sample:
                    cells, panels = snapshot(
                        m, r, streams["fields"], streams["walls"], peaks, volume
                    )
                    summary["field_rows"] += cells
                    summary["wall_rows"] += panels
                    sample += 1
            except ValueError as exc:
                raise ValueError(f"step {i}: {exc}") from exc
        if time != m.samples:
            raise ValueError(f"truncated steps.csv, ended at {time} s")
        for name in ("fields", "walls"):
            if next(streams[name], None) is not None:
                raise ValueError(f"unexpected extra rows in {name}.csv")
        return summary | peaks


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("case", type=Path, nargs="+", metavar="CASE_DIR")
    args = parser.parse_args(argv)
    rows = []
    for case in args.case:
        try:
            rows.append(audit(case))
        except (OSError, csv.Error, ValueError, ArithmeticError) as exc:
            parser.error(f"{case}: {exc}")
    writer = csv.DictWriter(sys.stdout, rows[0].keys(), lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)


if __name__ == "__main__":
    main()
