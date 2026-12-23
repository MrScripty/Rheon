"""Check the upstream +X pressure response for one open, uniform bracket run.

Supply a folder containing response.csv, history.csv, budget.csv and patches.csv.
A forced strip label ends in -forced before the optional @depth in metres.
Tapered strips always specify a physical depth and cannot select a core.
Graded edge strips append #core=NAME#outer=N, with a lower count outside the core.
An optional #first=M sets the minimum in the refined part of a cut first parent.
When present, viscous.csv must agree with that label. All means are time weighted.
Strip terms group part of the viscous response by wall normal. Stage vectors
group the scalar force by predictor velocity axis. Only the stage totals and
prescribed pressure enter the prediction.
"""

import argparse
import csv
import json
import math
from decimal import Decimal, ROUND_HALF_UP
from itertools import groupby
from pathlib import Path
from typing import NamedTuple

from bracket_alignment_inputs import MAX_UNIFORM_EDGE, WORK
from bracket_patches import AREAS, HEADER, Case, read_loads, step_loads, translated_faces
from bracket_startup import (AVERAGED_BUDGET, BUDGET, DUAL, TRACES, check_balance,
                             inlet_speed, inlet_volume, same_time)
from compare_bracket_walls import OPEN


LEDGER = (*("wall_strips" if k == "planar" else k for k in BUDGET), *DUAL, *TRACES, "integrated")
ENERGY = (*WORK, "implicit_damping_j", "explicit_correction_j", "wall_strips")
STRIP_WORK = ("strip_source_work_j", "strip_reset_work_j")
STRIP_METHODS = ("strip", "edge-strip", "tapered-strip")
FORCED_METHODS = tuple(method+"-forced" for method in STRIP_METHODS)
STRIP_CORES = ("all", "x", "y", "z", "front", "inner", "tip")
UPSTREAM = "−X 0.21"
STAGES = ("prior", "transport", "viscosity", "forcing", "inlet")
OFFSETS = tuple(f"offset_{d}_cells" for d in "xyz")
CLOCK_AND_WALL = ("step", "time_s", "dt_s", "edge", *OFFSETS, "wall_method", "wall_strips")
RESPONSE = (
    *CLOCK_AND_WALL,
    "patches", "force_n", "cell_force_n", "prescribed_n", "residual_n",
    *(f"{stage}_{d}_n" for stage in (*STAGES, "strip", "strip_wall", "fallback") for d in "xyz"),
    "oblique_n",
)


def records(path, fields, numeric=True, *, optional_group=()):
    with path.open(encoding="utf-8", newline="") as source:
        reader = csv.DictReader(source, strict=True)
        header = reader.fieldnames or []
        if any(k in header for k in optional_group):
            if tuple(header[-len(optional_group):]) != optional_group:
                raise ValueError(f"Expected complete trailing strip columns in {path}")
            fields = (*fields, *optional_group)
        if len(header) != len(fields) or set(header) != set(fields):
            raise ValueError(f"Expected strip columns in {path}")
        for row in reader:
            if None in row or None in row.values():
                raise ValueError(f"Wrong number of fields in {path} line {reader.line_num}")
            if numeric:
                row = {k: float(v) for k, v in row.items()}
                if not all(map(math.isfinite, row.values())):
                    raise ValueError(f"Nonfinite value in {path} line {reader.line_num}")
            yield row


def patches(case, strips, offset, *, shear_by_normal=None):
    """Optionally collect a signed force matrix (normal, component) per step."""
    faces = translated_faces(case.edge, tuple(v/case.edge for v in offset))
    loads, geometry = [], []

    def checked(reader):
        for row in reader:
            if len(row) != len(HEADER)+1 or row[-1] != str(strips):
                raise ValueError("Missing or inconsistent patch strip count")
            yield row[:-1]

    def collect_shear(rows):
        terms = [[[] for _ in range(3)] for _ in range(3)]
        for index, row in enumerate(rows):
            # step_loads validates each row and records the first step's
            # geometry before requesting the next patch.
            yield row
            axis, area = geometry[index][-2:]
            for component, value in enumerate(row[-3:]):
                terms[axis][component].append(float(value)*area)
        shear_by_normal.append([tuple(map(math.fsum, normal)) for normal in terms])

    with case.path.open(encoding="utf-8", newline="") as stream:
        reader = csv.reader(stream, strict=True)
        if tuple(next(reader, ())) != (*HEADER, "wall_strips"):
            raise ValueError("Expected interval strip patches")
        for i, (step, rows) in enumerate(groupby(checked(reader), key=lambda r: r[0]), 1):
            if step != str(i) or i > len(case.history["dt"]):
                raise ValueError("Unexpected patch step")
            if shear_by_normal is not None:
                rows = collect_shear(rows)
            loads.append(step_loads(case, i, rows, geometry, faces))
    if len(loads) != len(case.history["dt"]):
        raise ValueError("Missing interval patches")
    return loads, geometry


def response_rows(path, columns=RESPONSE):
    with path.open(encoding="utf-8", newline="") as source:
        reader = csv.reader(source, strict=True)
        if tuple(next(reader, ())) != columns:
            raise ValueError(f"Expected the {len(columns)}-column pressure response schema in {path}")
        for row in reader:
            if len(row) != len(columns):
                raise ValueError(f"Wrong number of fields in {path} line {reader.line_num}")
            yield dict(zip(columns, row))


class StripSelection(NamedTuple):
    core: str
    outer_strips: int | None
    first_layers: int | None

    def metadata(self):
        return {k: v for k, v in self._asdict().items() if k != "core" and v is not None}


def strip_selection(label, strips):
    """Validate the ordered suffix emitted by the bracket CLI."""
    stem, selected, choice = label.partition("#core=")
    method, separator, _ = stem.partition("@")
    core, graded, options = choice.partition("#outer=")
    count, minimum, layers = options.partition("#first=")
    eligible = separator and method in ("edge-strip", "edge-strip-forced")
    if "#first=" in stem or "#first=" in core:
        raise ValueError("A first-layer minimum requires graded strips")
    if "#outer=" in stem or selected and (not eligible or core not in STRIP_CORES):
        raise ValueError("Invalid edge strip core selection")
    if graded and (not 2 <= strips <= 32 or count not in map(str, range(2, strips))):
        raise ValueError("Invalid outer strip count")
    outer = int(count) if graded else None
    if minimum and layers not in map(str, range(1, outer+1)):
        raise ValueError("Invalid first-layer minimum")
    return StripSelection(core or "full", outer, int(layers) if minimum else None)


def graded_spacing(method, edge, strips):
    """Match both physical layer spacings and the same minimum across grid densities."""
    selection = strip_selection(method, strips)
    if selection.outer_strips is None:
        return {}
    controls = {"nominal_outer_layers_per_m": edge*selection.outer_strips}
    if selection.first_layers is not None:
        controls["first_layers"] = selection.first_layers
    return controls


def strip_depth(label, strips):
    """Validate the solver's wall method and optional physical depth label."""
    strip_selection(label, strips)
    method, separator, text = label.partition("#core=")[0].partition("@")
    if not separator and method in ("full-cell", "planar", "average") and strips == 0:
        return None
    if method not in (*STRIP_METHODS, *FORCED_METHODS) or not 2 <= strips <= 32:
        raise ValueError("Invalid wall method or strip count")
    if not separator:
        if method.removesuffix("-forced") == "tapered-strip":
            raise ValueError("Tapered strips require a physical strip depth")
        return None
    try:
        depth = float(text)
    except ValueError:
        raise ValueError("Invalid strip depth in wall method") from None
    if not math.isfinite(depth) or depth <= 0:
        raise ValueError("Expected a positive finite strip depth")

    # Rust Display uses fixed notation and rounds exact shortest-decimal
    # ties up for positive values. Python repr may instead round ties down.
    shortest = Decimal(repr(depth))
    rounded = Decimal.from_float(depth).quantize(shortest, rounding=ROUND_HALF_UP)
    canonical = format(max(shortest, rounded), "f").removesuffix(".0")
    if text != canonical:
        raise ValueError("Noncanonical strip depth in wall method")
    return depth


def responses(path, *, columns=RESPONSE):
    result = []
    for i, row in enumerate(response_rows(path, columns), 1):
        method = row.pop("wall_method")
        if i > 32768 or row["step"] != str(i):
            raise ValueError(f"Invalid response sequence at step {i}")
        values = {k: float(v) for k, v in row.items()}
        if not all(map(math.isfinite, values.values())):
            raise ValueError(f"Nonfinite response at step {i}")
        edge, strips, count = (int(row[k]) for k in ("edge", "wall_strips", "patches"))
        offset = tuple(values[k] for k in OFFSETS)
        if not 8 <= edge <= MAX_UNIFORM_EDGE or count <= 0:
            raise ValueError(f"Invalid grid or patch count at step {i}")
        config = edge, method, strips, count, offset
        if i == 1:
            first = config
            depth = strip_depth(method, strips)
            if "#core=" in method and (edge % 32 or any(offset)):
                raise ValueError("Strip core selection needs a centred grid divisible by 32")
            if any(values[f"prior_{d}_n"] for d in "xyz"):
                raise ValueError("Expected a bracket ramp from rest")
        elif first != config:
            raise ValueError(f"Changing response grid, wall method, patches or offsets at step {i}")
        if not strips and any(values[f"{s}_{d}_n"] for s in ("strip", "strip_wall") for d in "xyz"):
            raise ValueError(f"Unexpected strip subset for {method} at step {i}")
        if values["oblique_n"] != 0.:
            raise ValueError(f"Unexpected oblique wall on an axis-aligned bracket at step {i}")

        # The producer compensates the signed sum including the actual
        # force. Subtracting a rounded prediction can erase a small residual.
        parts = [values["prescribed_n"], *(values[f"{s}_{d}_n"] for s in STAGES for d in "xyz")]
        residual = math.fsum([values["force_n"], *(-v for v in parts)])
        tolerance = 8 * math.ulp(max(abs(values["force_n"]), *map(abs, parts)))
        if abs(residual - values["residual_n"]) > tolerance or residual * values["residual_n"] < 0.:
            raise ValueError(f"Signed pressure prediction residual disagrees at step {i}")
        values["predicted_n"] = math.fsum(parts)
        result.append(values)
    if not result:
        raise ValueError("No accepted response steps")
    return first, result, depth


def check_forcing(r, b, inlet_coefficient):
    i, dt = int(r["step"]), r["dt_s"]
    start, end = b["inlet_start_m_s"], b["inlet_end_m_s"]
    # This example has zero outlet pressure and gravity. Its one inlet
    # changes only X. A fixed adjoint maps that change to a fixed impulse
    # per unit speed, also on a nonuniform clock.
    if (b["outlet_pa"] or b["gravity_x_ns"] or r["prescribed_n"] or
            any(r[f"forcing_{d}_n"] for d in "xyz") or r["inlet_y_n"] or r["inlet_z_n"]):
        raise ValueError(f"Unexpected boundary or body forcing at step {i}")
    if inlet_coefficient is None and end != start:
        inlet_coefficient = r["inlet_x_n"] * dt / (end - start)
    if not math.isclose(r["inlet_x_n"] * dt, (inlet_coefficient or 0.) * (end-start), rel_tol=1e-12):
        raise ValueError(f"Inlet pressure response disagrees with speed change at step {i}")
    return inlet_coefficient


def check_strip_label(method, work):
    forced = method.partition("@")[0] in FORCED_METHODS
    if forced != ("strip_source_work_j" in work):
        raise ValueError("Wall forcing label disagrees with viscous work columns")


def check_energy(w, budget, previous):
    # Kinetic energy includes internal modes. Reproduce the reported
    # order of arithmetic, with strip work already included once.
    step = int(w["step"])
    net = w["kinetic_after_j"] - w["kinetic_before_j"] - w["prescribed_work_j"]
    damping = w["implicit_damping_j"]
    error = abs(net + w["dt_s"]*w["dissipation_w"] + damping - w["explicit_correction_j"])
    tol = w["arithmetic_budget_j"]
    if (min(w["kinetic_before_j"], w["kinetic_after_j"], damping, w["dissipation_w"],
            w["spectral_bound_s_inv"]) < 0
            or not 0 <= w["work_error_w"] <= w["work_budget_w"]
            or not 0 <= error <= tol or net > tol or error != w["identity_error_j"]):
        raise ValueError(f"Viscous energy mismatch at step {step}")
    if "strip_source_work_j" in w:
        # The bracket inlet has area 1 m². The normal traction acts at
        # its interval-mean speed, even on steps crossing the end of the ramp.
        dt = w["dt_s"]
        speed = inlet_volume(previous, dt, budget["target_m_s"], budget["ramp_s"]) / dt
        inlet = speed * budget["inlet_viscosity_x_ns"]
        parts = [inlet, *(w[k] for k in STRIP_WORK)]
        # Two independent sums over inlet faces can nearly cancel.
        # Bound this small check separately from the full solver budget.
        scale = max(w["kinetic_before_j"], w["kinetic_after_j"], *map(abs, parts))
        if abs(w["prescribed_work_j"] - math.fsum(parts)) > min(tol, 32*math.ulp(scale)):
            raise ValueError(f"Inconsistent prescribed inlet and strip work at step {step}")


def intervals(folder, rows, edge, method, strips):
    history = records(folder/"history.csv", (*OPEN, "wall_strips") if strips else OPEN)
    columns = AVERAGED_BUDGET if method == "average" else BUDGET
    budget = records(folder/"budget.csv", LEDGER if strips else (*columns, *DUAL, *TRACES, "integrated"))
    h = dict(time=[], dt=[], pressure=[], viscous=[], applied=[])
    previous = momentum = 0.
    inlet_coefficient = None
    path = folder/"viscous.csv"
    viscous = (records(path, ENERGY if strips else WORK, optional_group=STRIP_WORK if strips else ())
               if path.exists() else [None]*len(rows))
    for i, (r, a, b, w) in enumerate(zip(rows, history, budget, viscous, strict=True), 1):
        t, dt = r["time_s"], r["dt_s"]
        if i == 1:
            target, ramp = b["target_m_s"], b["ramp_s"]
        if (t <= previous or dt <= 0 or previous + dt != t or
                any((v["step"], v["time_s"], v["dt_s"]) != (i, t, dt) for v in (a, b))):
            raise ValueError(f"Inconsistent accepted clock at step {i}")
        if (a.get("wall_strips", 0) != strips or b.get("wall_strips", 0) != strips
                or b.get("planar", 0) != int(method == "planar")
                or b.get("averaged", 0) != int(method == "average")):
            raise ValueError(f"Wall method or subdivisions disagree at step {i}")
        if (a["expanded"] or min(a["outlet_out_m3"], a["outlet_backflow_m3"]) < 0
                or b["momentum_before_x_ns"] != momentum
                or any(a[k] != b[k] for k in ("pressure_x_n", "viscous_x_n"))):
            raise ValueError(f"Uniform history and budget disagree at step {i}")
        start, end = b["inlet_start_m_s"], b["inlet_end_m_s"]
        if (target <= 0 or ramp <= 0 or (b["target_m_s"], b["ramp_s"], b["integrated"]) != (target, ramp, 1)
                or not math.isclose(start, inlet_speed(previous, target, ramp), rel_tol=1e-12)
                or not math.isclose(end, inlet_speed(t, target, ramp), rel_tol=1e-12)
                or not math.isclose(a["inlet_net_m3"], inlet_volume(previous, dt, target, ramp), rel_tol=1e-10)):
            raise ValueError(f"Expected a uniform integrated inlet ramp at step {i}")
        check_balance(b, edge, f"budget at step {i}")
        inlet_coefficient = check_forcing(r, b, inlet_coefficient)
        if w is not None:
            check_strip_label(method, w)
            if any(w[k] != r[k] for k in WORK[:7]) or w.get("wall_strips", 0) != strips:
                raise ValueError(f"Inconsistent viscous clock, grid or placement at step {i}")
            if strips:
                check_energy(w, b, previous)
        h["time"].append(t)
        h["dt"].append(dt)
        h["pressure"].append(a["pressure_x_n"])
        h["applied"].append((b["solid_pressure_x_ns"] - b["pressure_discretization_x_ns"])/dt)
        h["viscous"].append(a["viscous_x_n"])
        previous, momentum = t, b["momentum_after_x_ns"]
    split = [i+1 for i, t in enumerate(h["time"][:-1]) if same_time(t, ramp)]
    if len(split) != 1:
        raise ValueError("Expected one interior accepted ramp endpoint")
    return Case(folder/"patches.csv", edge, method, target, ramp, True, h, split[0])


def window(rows, start):
    duration = math.fsum(r["dt_s"] for r in rows)

    def mean(key):
        return math.fsum(r["dt_s"]*r[key] for r in rows) / duration

    def vector(stage):
        components = {d: f"{stage}_{d}_n" for d in "xyz"}
        result = {d: mean(k) for d, k in components.items()}
        # Prior velocity components can nearly cancel in the projection.
        result["total"] = math.fsum(r["dt_s"] * math.fsum(r[k] for k in components.values())
                                    for r in rows) / duration
        return result

    stages = {s: vector(s) for s in STAGES}
    strip = vector("strip")
    strip_wall, fallback = vector("strip_wall"), vector("fallback")
    wall = math.fsum([strip_wall["total"], fallback["total"], mean("oblique_n")])
    viscous = stages["viscosity"]["total"]
    return dict(
        start_s=start, end_s=rows[-1]["time_s"], duration_s=duration, steps=len(rows),
        mean_force_n=mean("force_n"), mean_cell_force_n=mean("cell_force_n"),
        mean_reconstruction_n=mean("reconstruction_n"), mean_prescribed_n=mean("prescribed_n"),
        mean_stage_n=stages, mean_predicted_n=mean("predicted_n"), mean_residual_n=mean("residual_n"),
        peak_abs_residual_n=max(abs(r["residual_n"]) for r in rows),
        mean_strip_subset_by_normal_n=strip,
        mean_other_viscosity_n=viscous-strip["total"],
        mean_strip_wall_by_normal_n=strip_wall, mean_fallback_by_normal_n=fallback,
        mean_oblique_n=mean("oblique_n"), mean_wall_n=wall, mean_bulk_and_internal_n=viscous-wall,
    )


def check_upstream(rows, count, loads, geometry):
    if count != sum(face == UPSTREAM for _, _, face, _, _ in geometry):
        raise ValueError("Response patch count disagrees with upstream geometry")
    for i, (step, r) in enumerate(zip(loads, rows, strict=True), 1):
        cell, correction, force, _ = step[UPSTREAM]
        for key, patch_sum in (("force_n", force), ("cell_force_n", cell)):
            if not math.isclose(r[key], patch_sum, rel_tol=1e-11, abs_tol=1e-14):
                raise ValueError(f"Upstream {key} disagrees with patches at step {i}")
        r["reconstruction_n"] = correction


def read_run(folder, *, shear_by_normal=None):
    """Check the response and the three companion exports in one patch pass."""
    (edge, method, strips, count, offset), rows, depth = responses(folder/"response.csv")
    case = intervals(folder, rows, edge, method, strips)
    if strips:
        loads, geometry = patches(case, strips, offset, shear_by_normal=shear_by_normal)
    elif shear_by_normal is not None:
        raise ValueError("Wall regions require a strip, edge-strip or tapered-strip run")
    else:
        geometry = []
        loads = read_loads(case, shift=tuple(v/edge for v in offset), geometry=geometry)
    check_upstream(rows, count, loads, geometry)
    metadata = dict(edge=edge, offset_cells=offset, wall_method=method, wall_strips=strips,
                    target_m_s=case.target, ramp_s=case.ramp)
    if depth is not None:
        metadata["strip_depth_m"] = depth
    metadata.update(strip_selection(method, strips).metadata())
    return metadata, rows, case.split


def analyse(folder):
    metadata, rows, split = read_run(folder)
    return dict(**metadata, patches=int(rows[0]["patches"]), area_m2=AREAS[UPSTREAM],
                startup=window(rows[:split], 0.), hold=window(rows[split:], rows[split-1]["time_s"]))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    args = parser.parse_args()
    try:
        print(json.dumps(analyse(args.directory), indent=2, allow_nan=False))
    except (ValueError, OSError, ArithmeticError, csv.Error) as exc:
        parser.error(str(exc))
