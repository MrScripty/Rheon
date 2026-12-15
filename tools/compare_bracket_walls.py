"""Compare endpoint tractions from --wall-csv or --wall-units-csv.

Use a uniform reference and nested runs with the same finest Cartesian spacing.
Complete wall-unit exports enable a shared dimensionless y+ map.
Use either periodic or inlet histories throughout a single comparison.
Only the example bracket in the unit cube is supported. No external packages.
"""

import argparse
import csv
import json
import math
from pathlib import Path

FIELDS = ("x_m", "y_m", "z_m", "nx", "ny", "nz", "area_m2",
          "shear_x_pa", "shear_y_pa", "shear_z_pa")
UNIT_FIELDS = ("sample_i", "sample_j", "sample_k", "normal_distance_m",
               "friction_velocity_m_s", "y_plus")
STENCIL_FIELDS = ("sample_distance_m", "wall_stencil", "cut_weight")
WALL_AREA = 0.37 * 0.44
HISTORY = ("step", "time_s", "dt_s", "pressure_x_n", "viscous_x_n")
PERIODIC = (*HISTORY, "reaction_x_n", "expanded")
VOLUMES = ("inlet_net_m3", "outlet_out_m3", "outlet_backflow_m3")
OPEN = (*HISTORY, *VOLUMES, "expanded")


def read_y_plus(row, vector, edge):
    """Validate local sample coordinates and SI values without assuming a material."""
    try:
        indices = [int(row[k]) for k in UNIT_FIELDS[:3]]
        distance = float(row["normal_distance_m"])
        speed = float(row["friction_velocity_m_s"])
        y_plus = None if row["y_plus"] == "" else float(row["y_plus"])
    except (TypeError, ValueError) as error:
        raise ValueError("Malformed wall-unit sample") from error
    if (None in row or any(i < 0 or i >= edge for i in indices)
            or not math.isfinite(distance) or distance <= 0
            or not math.isfinite(speed) or speed < 0
            or (speed == 0) != (math.hypot(*vector) == 0)
            or (y_plus is None and speed != 0)
            or (y_plus is not None and (not math.isfinite(y_plus) or y_plus < 0
                                        or (y_plus == 0) != (speed == 0)))):
        raise ValueError("Invalid wall-unit sample or missing y+ under nonzero shear")
    return indices, distance, y_plus


def stencil_sample_distance(row, edge, distance):
    """Check the effective y+ distance and return the full-cell sample distance."""
    stencil = row["wall_stencil"]
    averaged = "wall_method" in row
    if averaged and row["wall_method"] != "average":
        raise ValueError("Expected average wall method in every wall-unit row")
    try:
        sample = float(row["sample_distance_m"])
        weight = None if row["cut_weight"] == "" else float(row["cut_weight"])
    except (TypeError, ValueError) as error:
        raise ValueError("Malformed wall stencil") from error
    if not math.isfinite(sample) or sample <= 0:
        raise ValueError("Invalid wall stencil sample distance")
    if stencil == "blend":
        if weight is None or not 0 < weight < 1:
            raise ValueError("Invalid wall stencil cut weight")
        if averaged:
            # The first full centre lies half a cell past the wet slab.
            # Its thickness in cells is also the blend weight. For an
            # aperture average use the centroid of the wet slab.
            if abs(sample * edge - (weight + .5)) > 1e-9:
                raise ValueError("Average blend weight disagrees with wet thickness")
            cut = weight / (2 * edge)
        else:
            # The cut-cell centre can be inside the solid. Its distance
            # then contributes zero, even in a translated block.
            cut = max(0., sample - 1 / edge)
        effective = (1 - weight) * sample + weight * cut
    elif stencil in ("full", "extrapolation") and weight is None:
        if averaged and stencil == "extrapolation" and abs(sample * edge - .5) > 1e-9:
            raise ValueError("Average extrapolation needs a grid-aligned wall")
        effective = sample
    else:
        raise ValueError("Unknown wall stencil or unexpected cut weight")
    if not math.isclose(effective, distance, rel_tol=1e-12, abs_tol=1e-13):
        raise ValueError("Effective distance disagrees with wall stencil")
    return sample


def read_wall(path, edge=256, *, include_units=False):
    time, rows, y_plus, _ = read_snapshot(path, edge)
    return (time, rows, y_plus) if include_units else (time, rows)


def read_snapshot(path, edge, *, uniform=False):
    """Read patch and wall-unit fields, preserving the original tuple format."""
    return read_snapshot_with_method(path, edge, uniform=uniform)[0]


def read_snapshot_with_method(path, edge, *, uniform=False):
    """For uniform runs check the full-cell centre and average the inner y+ spacing.

    A planar blend's effective spacing in metres differs from its sample distance.
    """
    rows = {}
    inner_distances = []
    time = None
    with path.open(encoding="utf-8", newline="") as source:
        reader = csv.DictReader(source)
        header = reader.fieldnames or []
        averaged = "wall_method" in header
        planar = any(k in header for k in STENCIL_FIELDS)
        if averaged and (not planar or header[-1] != "wall_method" or "wall_strips" in header):
            raise ValueError(f"{path} has inconsistent averaged wall-unit columns")
        units = planar or any(k in header for k in UNIT_FIELDS)
        required = (*UNIT_FIELDS, *STENCIL_FIELDS) if planar else UNIT_FIELDS
        if units and (len(header) != len(set(header)) or not set(required).issubset(header)):
            raise ValueError(f"{path} has incomplete or duplicate wall-unit columns")
        y_plus = {} if units else None
        for index, row in enumerate(reader):
            if planar and (None in row or None in row.values()):
                raise ValueError(f"{path} has a malformed wall stencil row")
            if index >= 500_000 or int(row["patch"]) != index:
                raise ValueError(f"{path} has an invalid patch sequence or exceeds 500,000 patches")
            t = float(row["time_s"])
            if time is None:
                time = t
            values = tuple(float(row[name]) for name in FIELDS)
            if t != time or not math.isfinite(t) or t <= 0 or not all(map(math.isfinite, values)):
                raise ValueError(f"{path} has inconsistent times or nonfinite values")
            # Re-clipping in a translated block changes the last few binary digits.
            key = tuple(round(v, 10) for v in values[:6])
            area, vector = values[6], values[7:]
            if key in rows or area <= 0 or not math.isclose(math.hypot(*key[3:]), 1.0):
                raise ValueError(f"{path} has ambiguous patch correspondence or geometry")
            rows[key] = area, vector
            if units:
                indices, distance, value = read_y_plus(row, vector, edge)
                sample = stencil_sample_distance(row, edge, distance) if planar else distance
                if uniform:
                    # Sample indices are local to the actual grid. A partial block
                    # has a translated origin and cannot stand in for the unit cube.
                    normal_distance = math.fsum(
                        ((indices[d] + .5) / edge - values[d]) * values[d + 3]
                        for d in range(3)
                    )
                    if not math.isclose(normal_distance, sample, abs_tol=1e-13):
                        raise ValueError(f"{path} sample distance disagrees with uniform grid")
                    if key[0] == .42 and key[3] == 1:
                        inner_distances.append(area * distance)
                if value is None:
                    # Inviscid patches have no y+. Never substitute zero or
                    # compare area averages over different parts of the wall.
                    y_plus = None
                elif y_plus is not None:
                    y_plus[key] = value
    if not math.isclose(math.fsum(a for a, _ in rows.values()), 1.4198):
        raise ValueError(f"{path} does not cover the benchmark bracket")
    spacing = math.fsum(inner_distances) / WALL_AREA if inner_distances else None
    method = "average" if averaged else "planar" if planar else "full-cell"
    return (time, rows, y_plus, spacing), method


def compare(ref, sample, edge, y_plus=None):
    if ref.keys() != sample.keys():
        raise ValueError("The surface patches differ. Compare runs at the same fine spacing.")
    ymin, ymax = math.floor(edge * 0.42), math.ceil(edge * 0.79)
    zmin, zmax = math.floor(edge * 0.28), math.ceil(edge * 0.72)
    width = zmax - zmin
    bins = [[0.0, 0.0, 0.0] for _ in range(width * (ymax - ymin))]
    wall_units = [0.] * len(bins)
    inner_peak = 0.
    errors, scales = [], []
    for key, (area, vector) in ref.items():
        measured_area, traction = sample[key]
        if not math.isclose(area, measured_area, rel_tol=1e-8, abs_tol=1e-16):
            raise ValueError("A patch area changed between grids")
        deviation = math.dist(vector, traction)
        errors.append(area * deviation**2)
        scales.append(area * math.hypot(*vector)**2)
        x, y, z, nx, _, _ = key
        if x != 0.42 or nx != 1:
            continue
        if not (0.42 < y < 0.79 and 0.28 < z < 0.72):
            raise ValueError("The inner wall is outside the benchmark bounds")
        col = math.floor(edge * z) - zmin
        row = ymax - 1 - math.floor(edge * y)
        index = row * width + col
        cell = bins[index]
        cell[0] += area
        cell[1] += area * math.hypot(*traction)
        cell[2] += area * deviation
        if y_plus is not None:
            wall_units[index] += area * y_plus[key]
            inner_peak = max(inner_peak, y_plus[key])
    if not math.isclose(math.fsum(r[0] for r in bins), WALL_AREA):
        raise ValueError("Inner wall coverage is incomplete")
    # A clipped triangle may share a face with another triangle.
    for index, (area, _, _) in enumerate(bins):
        row, col = divmod(index, width)
        j, k = ymax - 1 - row, col + zmin
        dy = min((j + 1) / edge, 0.79) - max(j / edge, 0.42)
        dz = min((k + 1) / edge, 0.72) - max(k / edge, 0.28)
        if not math.isclose(area, dy * dz, rel_tol=1e-8):
            raise ValueError("Cartesian bin coverage differs. Check --edge.")
    scale = math.fsum(scales)
    if scale == 0:
        raise ValueError("A zero reference field has no relative error")
    result = {
        "l2": 100 * math.sqrt(math.fsum(errors) / scale),
        "mean": 1000 * math.fsum(r[1] for r in bins) / WALL_AREA,
        "stress": [round(1000 * s / a, 7) for a, s, _ in bins],
        "error": [round(1000 * e / a, 7) for a, _, e in bins],
    }
    if y_plus is not None:
        total = math.fsum(a for a, _ in sample.values())
        result.update(
            yPlus=[value / cell[0] for value, cell in zip(wall_units, bins)],
            innerYMean=math.fsum(wall_units) / WALL_AREA,
            innerYPeak=inner_peak,
            wholeYMean=math.fsum(area * y_plus[k] for k, (area, _) in sample.items()) / total,
            wholeYPeak=max(y_plus.values()),
        )
    return result


def add_transport(path, row, transport):
    """Outlet backflow returns to the domain. Preserve the signed step residual."""
    inlet, out, backflow = (float(row[k]) for k in VOLUMES)
    outlet = out - backflow
    balance = inlet - outlet
    if (not all(map(math.isfinite, (inlet, out, backflow, outlet, balance)))
            or min(inlet, out, backflow) < 0):
        raise ValueError(f"{path} has invalid transported volumes")
    transport["inlet"].append(inlet)
    transport["outlet"].append(outlet)
    transport["backflow"].append(backflow)
    transport["balance"].append(balance)


def add_reaction(path, row, result, step, surface, dt):
    force = float(row["reaction_x_n"])
    if not math.isfinite(surface - force):
        raise ValueError(f"{path} has a nonfinite force gap")
    result["reaction"].append(force)
    # Histories written before the transfer audit have only an
    # expansion flag. A missing measurement is distinct from zero.
    if "transfer_x_ns" in row:
        transfer = float(row["transfer_x_ns"])
        if (not math.isfinite(transfer / dt) or
                (row["expanded"] == "0" and transfer != 0.)):
            raise ValueError(f"{path} has inconsistent transfer momentum")
        if not math.isfinite(surface - force - transfer / dt):
            raise ValueError(f"{path} has a nonfinite force gap")
        if row["expanded"] == "1":
            result["transfers"].append(dict(index=step - 1, momentum=transfer, rate=transfer / dt))


def read_history(wall, endpoint, reference=None):
    """Read the adjacent force history only on explicit request."""
    path = wall.with_suffix(".history.csv")
    result = {key: [] for key in ("time", "dt", "pressure", "viscous", "expanded")}
    impulse = []
    previous = 0.
    with path.open(encoding="utf-8", newline="") as source:
        reader = csv.DictReader(source)
        header = tuple(reader.fieldnames or ())
        if header == OPEN:
            result["transport"] = dict(inlet=[], outlet=[], backflow=[], balance=[])
        elif header in (PERIODIC, (*PERIODIC, "transfer_x_ns")):
            result.update(reaction=[], transfers=[])
        else:
            raise ValueError(f"{path} needs a periodic or inlet bracket history header")
        if reference is not None and ("transport" in reference) != ("transport" in result):
            raise ValueError("Cannot mix periodic and inlet histories")
        for step, row in enumerate(reader, 1):
            if None in row or None in row.values():
                raise ValueError(f"{path} has an incorrect number of history columns")
            if step > 32768 or int(row["step"]) != step or row["expanded"] not in ("0", "1"):
                raise ValueError(f"{path} has an invalid or excessive step sequence")
            t, dt, p, v = (float(row[name]) for name in HISTORY[1:])
            if not all(math.isfinite(x) for x in (t, dt, p, v, p + v, p * dt, (p + v) * dt)):
                raise ValueError(f"{path} has a nonfinite time or force")
            if t <= previous or dt <= 0 or not math.isclose(previous + dt, t, rel_tol=1e-13):
                raise ValueError(f"{path} has inconsistent interval times")
            if header == OPEN:
                add_transport(path, row, result["transport"])
            else:
                add_reaction(path, row, result, step, p + v, dt)
            result["time"].append(t)
            result["dt"].append(dt)
            result["pressure"].append(p)
            result["viscous"].append(v)
            result["expanded"].append(row["expanded"] == "1")
            impulse.append((p + v) * dt)
            previous = t
    if not impulse or not math.isclose(previous, endpoint, rel_tol=1e-13):
        raise ValueError(f"{path} does not reach the wall snapshot time")
    times = result["time"]
    if reference is not None and (
        len(times) != len(reference["time"]) or
        any(not math.isclose(a, b, rel_tol=1e-13) for a, b in zip(times, reference["time"]))
    ):
        raise ValueError("Force histories require matching accepted step times")
    if "transport" in result:
        volumes = result["transport"]
        result["totals"] = {k: math.fsum(volumes[k]) for k in ("inlet", "outlet", "backflow")}
        result["totals"]["maxError"] = max(map(abs, volumes["balance"]))
    result["impulse"] = math.fsum(impulse)
    # Integrate each component directly. Subtraction can erase a small
    # viscous impulse when pressure dominates.
    for key in ("pressure", "viscous"):
        result[key + "Impulse"] = math.fsum(
            force * dt for force, dt in zip(result[key], result["dt"])
        )
    if reference is not None:
        # Use the same discrete history norm as the bracket study. Only
        # impulses include the duration of each accepted interval.
        def surface(history):
            return [p + v for p, v in zip(history["pressure"], history["viscous"])]

        def difference(sample, base):
            norm = math.hypot(*base)
            diff = math.hypot(*(a - b for a, b in zip(sample, base)))
            return 100 * (diff / norm) if norm else None

        def change(key):
            base = reference[key]
            return 100 * (result[key] / base - 1) if base else None

        result["forceL2"] = difference(surface(result), surface(reference))
        result["impulseChange"] = change("impulse")
        for key in ("pressure", "viscous"):
            result[key + "L2"] = difference(result[key], reference[key])
            result[key + "Change"] = change(key + "Impulse")
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--edge", type=int, required=True, help="uniform reference edge count")
    parser.add_argument("--output", type=Path, required=True, help="new local HTML report")
    parser.add_argument("--histories", action="store_true",
                        help="also read NAME.history.csv beside each NAME.csv wall file")
    parser.add_argument("reference", type=Path)
    parser.add_argument("runs", nargs="+", metavar="LABEL=FILE")
    args = parser.parse_args()
    if not 8 <= args.edge <= 256 or len(args.runs) > 12:
        parser.error("Use an edge in 8–256 and at most twelve comparisons.")
    try:
        time, ref, units = read_wall(args.reference, args.edge, include_units=True)
        reference = compare(ref, ref, args.edge, units)
        if args.histories:
            reference["history"] = read_history(args.reference, time)
        runs = []
        for item in args.runs:
            label, path = item.split("=", 1)
            if not label.strip() or len(label) > 64 or any(r["label"] == label for r in runs):
                raise ValueError("Use distinct labels of 1–64 characters")
            t, data, units = read_wall(Path(path), args.edge, include_units=True)
            if not math.isclose(t, time, rel_tol=1e-13):
                raise ValueError("Compare exports at the same physical time")
            result = compare(ref, data, args.edge, units)
            if args.histories:
                result["history"] = read_history(Path(path), t, reference["history"])
            print(f"{label}   relative vector L2 {result['l2']:.5f}%   inner mean {result['mean']:.6f} mPa")
            runs.append(dict(label=label, **result))
        report = dict(edge=args.edge, time=time, patches=len(ref), runs=runs,
                      reference=reference)
        encoded = json.dumps(report, allow_nan=False, separators=(",", ":")).replace("<", "\\u003c")
        template = Path(__file__).with_name("bracket_walls.html").read_text(encoding="utf-8")
        with args.output.open("x", encoding="utf-8") as target:
            target.write(template.replace("/*FIELD_DATA*/", encoded))
    except (OSError, KeyError, TypeError, ValueError, csv.Error, OverflowError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
