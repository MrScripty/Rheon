"""Validate the translated bracket and join its accepted-step exports."""

import csv
from dataclasses import dataclass
import math
from pathlib import Path

from bracket_patches import AREAS, means, read_case, read_loads
from bracket_startup import read_budget
from compare_bracket_walls import (FIELDS, STENCIL_FIELDS, UNIT_FIELDS,
                                   read_y_plus, stencil_sample_distance)


MAX_UNIFORM_EDGE = 256
WORK = ("step", "time_s", "dt_s", "edge", "offset_x_cells", "offset_y_cells",
        "offset_z_cells", "kinetic_before_j", "kinetic_after_j", "dissipation_w",
        "prescribed_work_j", "work_error_w", "work_budget_w", "identity_error_j",
        "arithmetic_budget_j", "spectral_bound_s_inv")
UPSTREAM, INNER, TIP, UNDERSIDE, SHELF, TOP, NEGATIVE, POSITIVE = AREAS


@dataclass
class Placement:
    edge: int
    axis: str
    offset: float
    shift: tuple
    time: list
    dt: list
    power: list


def read_work(path):
    """Recover the commanded grid and placement from the solver, never the filename."""
    time, duration, power = [], [], []
    with path.open(encoding="utf-8", newline="") as source:
        reader = csv.DictReader(source, strict=True)
        if tuple(reader.fieldnames or ()) != WORK:
            raise ValueError(f"Expected uniform viscous work columns in {path}")
        for step, row in enumerate(reader, 1):
            where = f"{path} at step {step}"
            if None in row or None in row.values() or step > 32768 or row["step"] != str(step):
                raise ValueError(f"Invalid work sequence or column count in {where}")
            v = {k: float(x) for k, x in row.items()}
            if not all(map(math.isfinite, v.values())):
                raise ValueError(f"Nonfinite viscous work in {where}")
            offsets = tuple(v[k] for k in WORK[4:7])
            if step == 1:
                n = int(row["edge"])
                placement = offsets
                if not 8 <= n <= MAX_UNIFORM_EDGE or sum(x != 0 for x in offsets) > 1 or max(map(abs, offsets)) > 1:
                    raise ValueError(f"Use one translation axis within one cell in {where}")
            if n != v["edge"] or offsets != placement:
                raise ValueError(f"Changing grid or placement in {where}")
            before, after = v["kinetic_before_j"], v["kinetic_after_j"]
            dissipation, tol = v["dissipation_w"], v["arithmetic_budget_j"]
            # The explicit update adds a nonnegative squared velocity increment
            # to the energy change relative to the instantaneous viscous work.
            change = after - before - v["prescribed_work_j"]
            if (min(before, after, dissipation, v["spectral_bound_s_inv"]) < 0
                    or not 0 <= v["identity_error_j"] <= tol
                    or not 0 <= v["work_error_w"] <= v["work_budget_w"]
                    or change > tol or change + v["dt_s"] * dissipation < -tol):
                raise ValueError(f"Invalid viscous work balance in {where}")
            time.append(v["time_s"])
            duration.append(v["dt_s"])
            power.append(dissipation)
    if not time:
        raise ValueError(f"No viscous work data in {path}")
    axis = next((axis for axis, x in zip("xyz", placement) if x), "")
    return Placement(n, axis, sum(placement), tuple(x/n for x in placement), time, duration, power)


def wall_distances(path, case, geometry):
    """Match each wall to the corresponding patch before averaging effective distances."""
    has_stencil = case.method in ("planar", "average")
    header = ("time_s", "patch", "cell", *FIELDS, "magnitude_pa", *UNIT_FIELDS)
    if has_stencil:
        header += STENCIL_FIELDS
    if case.method == "average":
        header += ("wall_method",)
    sums = {face: [] for face in AREAS}
    with path.open(encoding="utf-8", newline="") as source:
        reader = csv.DictReader(source, strict=True)
        if tuple(reader.fieldnames or ()) != header:
            raise ValueError(f"Wall units or stencil columns disagree with method in {path}")
        for i, (row, patch) in enumerate(zip(reader, geometry, strict=True)):
            place = f"{path} at patch {i}"
            cell, shape, face, axis, area = patch
            if (None in row or None in row.values() or row["patch"] != str(i)
                    or int(row["cell"]) != cell or float(row["time_s"]) != case.history["time"][-1]):
                raise ValueError(f"Wall sequence, cell or time disagrees with history in {place}")
            values = tuple(float(row[k]) for k in FIELDS)
            xyz, normal, shear = values[:3], values[3:6], values[7:]
            if (not all(map(math.isfinite, values)) or xyz != shape[:3] or values[6] != area
                    or normal != tuple(x/area for x in shape[3:]) or shear[axis] != 0
                    or not math.isclose(math.hypot(*shear), float(row["magnitude_pa"]), rel_tol=1e-12)):
                raise ValueError(f"Wall and interval patch disagree in {place}")
            indices, distance, _ = read_y_plus(row, shear, case.edge)
            full = stencil_sample_distance(row, case.edge, distance) if has_stencil else distance
            actual = normal[axis]*((indices[axis]+.5)/case.edge - xyz[axis])
            if not math.isclose(full, actual, rel_tol=1e-12, abs_tol=1e-13):
                raise ValueError(f"Wall sample and grid disagree in {place}")
            sums[face].append(area * distance)
    return {face: math.fsum(parts)/AREAS[face] for face, parts in sums.items()}


def read_run(filename, split):
    path = Path(filename)
    if not path.name.endswith(".viscous.csv"):
        raise ValueError("Supply NAME.viscous.csv with matching wall, patch, budget and history files")
    pos = read_work(path)
    stem = path.with_suffix("")
    case = read_case(f"{pos.edge}={stem.with_suffix('.patches.csv')}", split)
    h = case.history
    if (pos.time, pos.dt) != (h["time"], h["dt"]):
        raise ValueError(f"Viscous work clock disagrees with accepted history in {path}")
    _, _, _, audit = read_budget(stem.with_suffix(".budget.csv"), h, case.method, case.edge)
    geometry = []
    steps = read_loads(case, shift=pos.shift, geometry=geometry)
    distances = wall_distances(stem.with_suffix(".csv"), case, geometry)
    windows = []
    for name, indices in (("startup", range(case.split)), ("hold", range(case.split, len(steps)))):
        duration = math.fsum(pos.dt[i] for i in indices)
        forces = means(steps, pos.dt, indices)
        total = forces["Total"]

        def rate(key):
            return math.fsum(audit[key][i] for i in indices)/duration

        windows.append(dict(
            edge=case.edge, wall=case.method, axis=pos.axis, offset=pos.offset,
            window=name, start_s=pos.time[indices.start-1] if indices.start else 0.,
            end_s=pos.time[indices.stop-1], steps=len(indices), target_m_s=case.target,
            ramp_s=case.ramp, integrated=int(case.integrated),
            drag_n=total[4], pressure_n=total[2], shear_n=total[3],
            upstream_n=forces[UPSTREAM][2], upstream_cell_n=forces[UPSTREAM][0],
            inner_n=forces[INNER][2], tip_n=forces[TIP][2],
            underside_n=forces[UNDERSIDE][3], shelf_n=forces[SHELF][3], top_n=forces[TOP][3],
            negative_cap_n=forces[NEGATIVE][3], positive_cap_n=forces[POSITIVE][3],
            caps_n=forces[NEGATIVE][3]+forces[POSITIVE][3], normal_n=rate("solid_normal_x_ns"),
            reaction_n=total[4]-rate("residual_x_ns"),
            dissipation_w=math.fsum(pos.power[i]*pos.dt[i] for i in indices)/duration,
            underside_distance_m=distances[UNDERSIDE],
            caps_distance_m=.5*(distances[NEGATIVE]+distances[POSITIVE]),
            peak_closure_ns=max(abs(audit["closure_x_ns"][i]) for i in indices)))
    return (pos.time, pos.dt, case.target, case.ramp, case.integrated), windows
