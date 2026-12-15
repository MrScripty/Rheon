"""Check one uniform, integrated-inlet wall-strip bracket run. Print SI summaries.

Supply a directory with history.csv, budget.csv, viscous.csv, patches.csv and
units.csv. Forced runs include signed source and reset work in viscous.csv.
An optional response.csv supplies the physical strip depth when recorded.
Matched clocks, method and geometry cannot prove file identity.
"""

import argparse
import csv
import json
import math
from pathlib import Path

from bracket_alignment_inputs import MAX_UNIFORM_EDGE, WORK
from bracket_patches import Case, HEADER as HEADER, means
from bracket_response import (ENERGY, LEDGER, STRIP_WORK, check_energy, check_forcing,
                              check_strip_label, check_upstream, patches, records, responses, strip_selection)
from bracket_startup import FLUID, check_balance, inlet_speed, inlet_volume, same_time
from compare_bracket_walls import (FIELDS, OPEN, STENCIL_FIELDS, UNIT_FIELDS, read_y_plus,
                                   stencil_sample_distance)


SHARES = ("strip_fraction_x", "strip_fraction_y", "strip_fraction_z")
UNITS = ("time_s", "patch", "cell", *FIELDS, "magnitude_pa", *UNIT_FIELDS, *STENCIL_FIELDS,
         *SHARES, "wall_strips")


def intervals(folder):
    files = (records(folder/"history.csv", (*OPEN, "wall_strips")),
             records(folder/"budget.csv", LEDGER),
             records(folder/"viscous.csv", ENERGY, optional_group=STRIP_WORK))
    result = []
    previous = momentum = 0.
    for i, (h, b, w) in enumerate(zip(*files, strict=True), 1):
        if i == 1:
            n, strips = int(w["edge"]), int(w["wall_strips"])
            target, ramp = b["target_m_s"], b["ramp_s"]
            offset = tuple(w[k] for k in WORK[4:7])
            if not (8 <= n <= MAX_UNIFORM_EDGE and 2 <= strips <= 32 and target > 0 and ramp > 0):
                raise ValueError("Invalid grid, subdivisions or inlet")
        t, dt = h["time_s"], h["dt_s"]
        if (dt <= 0 or t <= previous or previous+dt != t or i > 32768 or
                any((row["step"], row["time_s"], row["dt_s"], row["wall_strips"])
                    != (i, t, dt, strips) for row in (h, b, w))):
            raise ValueError(f"Inconsistent step, clock or wall strip count at step {i}")
        if (h["expanded"] or w["edge"] != n or tuple(w[k] for k in WORK[4:7]) != offset
                or (b["target_m_s"], b["ramp_s"], b["integrated"]) != (target, ramp, 1)
                or any(h[k] != b[k] for k in ("pressure_x_n", "viscous_x_n"))
                or b["momentum_before_x_ns"] != momentum):
            raise ValueError(f"History, budget or placement mismatch at step {i}")
        if (min(h["outlet_out_m3"], h["outlet_backflow_m3"]) < 0 or
                not math.isclose(h["inlet_net_m3"], inlet_volume(previous, dt, target, ramp), rel_tol=1e-10)
                or not math.isclose(b["inlet_start_m_s"], inlet_speed(previous, target, ramp), rel_tol=1e-12)
                or not math.isclose(b["inlet_end_m_s"], inlet_speed(t, target, ramp), rel_tol=1e-12)):
            raise ValueError(f"Integrated inlet mismatch at step {i}")
        check_balance(b, n, f"step {i}")
        check_energy(w, b, previous)
        # Infer the solid reaction independently from exterior impulses
        # and the measured change in fluid momentum.
        reaction = math.fsum([*(b[k] for k in FLUID), momentum, -b["momentum_after_x_ns"]])
        result.append((h, b, w, reaction))
        previous, momentum = t, b["momentum_after_x_ns"]
    if not result:
        raise ValueError("No accepted steps")
    history = {key: [h[column] for h, *_ in result] for key, column in
               (("time", "time_s"), ("dt", "dt_s"), ("pressure", "pressure_x_n"),
                ("viscous", "viscous_x_n"))}
    split = [j+1 for j, t in enumerate(history["time"][:-1]) if same_time(t, ramp)]
    if len(split) != 1:
        raise ValueError("Expected an interior ramp endpoint")
    case = Case(folder/"patches.csv", n, "strip", target, ramp, True, history, split[0])
    return case, result, strips, offset


def coverage(case, geometry, strips):
    rows = records(case.path.with_name("units.csv"), UNITS, numeric=False)
    areas = dict(strip=0., partial=0., fallback=0.)
    refined = []
    for i, (row, patch) in enumerate(zip(rows, geometry, strict=True)):
        cell, shape, _, axis, area = patch
        data = tuple(float(row[k]) for k in FIELDS)
        shear = data[7:]
        magnitude = math.hypot(*shear)
        if (row["wall_strips"] != str(strips) or row["patch"] != str(i) or int(row["cell"]) != cell
                or float(row["time_s"]) != case.history["time"][-1]
                or data[:3] != shape[:3] or data[3:6] != tuple(a/area for a in shape[3:])
                or data[6] != area or shear[axis] != 0 or not math.isfinite(magnitude)
                or not math.isclose(magnitude, float(row["magnitude_pa"]), rel_tol=1e-12)):
            raise ValueError(f"Endpoint disagrees with patch {i}")
        indices, distance, y = read_y_plus(row, shear, case.edge)
        anchor = data[3+axis]*((indices[axis]+.5)/case.edge - shape[axis])
        speed = math.sqrt(magnitude)
        if (not math.isclose(anchor, float(row["sample_distance_m"]), rel_tol=1e-12, abs_tol=1e-13)
                or not math.isclose(speed, float(row["friction_velocity_m_s"]), rel_tol=1e-12)
                or y is None or not math.isclose(y, distance*speed/.001, rel_tol=1e-12)):
            raise ValueError(f"Invalid wall units at patch {i}")
        shares = tuple(float(row[k]) for k in SHARES)
        if shares[axis] or any(f not in (0, .5, 1) for f in shares):
            raise ValueError(f"Invalid tangential strip coverage at patch {i}")
        fraction = sum(shares)/2
        if fraction:
            label = "strip" if fraction == 1 else "strip-partial"
            if row["wall_stencil"] != label or row["cut_weight"] or distance > anchor+1e-13:
                raise ValueError(f"Invalid strip stencil at patch {i}")
            refined.append(area*fraction)
            areas["strip" if fraction == 1 else "partial"] += area
        else:
            stencil_sample_distance(row, case.edge, distance)
            areas["fallback"] += area
    # One staggered column covers two adjacent half footprints. The
    # fraction above averages two tangential components, hence the 2.
    refined_area = math.fsum(refined)
    count = 2*case.edge**2*refined_area
    if not refined or not math.isclose(count, round(count), rel_tol=1e-9):
        raise ValueError("Incomplete strip column footprints")
    return dict(patches=len(geometry), full_m2=areas["strip"], partial_m2=areas["partial"],
                fallback_m2=areas["fallback"], columns=round(count),
                tangential_fraction=refined_area/sum(areas.values()))


def analyse(folder):
    case, samples, strips, offset = intervals(folder)
    first_work = samples[0][2]
    forced = "strip_source_work_j" in first_work
    metadata = dict(wall_strip_forcing=True) if forced else {}
    response = folder/"response.csv"
    if response.exists():
        (edge, method, subdivisions, count, placement), rows, depth = responses(response)
        check_strip_label(method, first_work)
        if (edge, subdivisions, placement) != (case.edge, strips, offset):
            raise ValueError("Response and viscous grid, subdivisions or placement disagree")
        inlet_coefficient = None
        for row, (h, b, *_) in zip(rows, samples, strict=True):
            if (row["time_s"], row["dt_s"]) != (h["time_s"], h["dt_s"]):
                raise ValueError(f"Inconsistent response clock at step {int(row['step'])}")
            inlet_coefficient = check_forcing(row, b, inlet_coefficient)
        if forced or depth is not None:
            metadata["wall_method"] = method
        if depth is not None:
            metadata["strip_depth_m"] = depth
        metadata.update(strip_selection(method, strips).metadata())
    else:
        rows = None
    loads, geometry = patches(case, strips, offset)
    if rows is not None:
        check_upstream(rows, count, loads, geometry)

    def window(start, end):
        steps = samples[start:end]
        dt = case.history["dt"]
        duration = math.fsum(dt[start:end])
        pressure, shear, total = means(loads, dt, range(start, end))["Total"][2:]
        work = {k: math.fsum(w[k] for _, _, w, _ in steps)
                for k in (*STRIP_WORK, "prescribed_work_j")} if forced else {}
        # Pressure on the solid inferred from the discrete gradient equals
        # exterior pressure impulse minus the applied fluid impulse. The
        # solver reports the latter minus (exterior - reconstructed solid).
        applied = math.fsum(x for _, b, _, _ in steps
                            for x in (b["solid_pressure_x_ns"], -b["pressure_discretization_x_ns"]))
        return dict(steps=end-start, duration_s=duration, mean_pressure_x_n=pressure,
                    mean_applied_pressure_x_n=applied/duration,
                    mean_shear_x_n=shear, mean_force_x_n=total,
                    mean_reaction_x_n=math.fsum(r for *_, r in steps)/duration,
                    peak_closure_x_ns=max(abs(b["closure_x_ns"]) for _, b, *_ in steps),
                    volume_error_m3=math.fsum(h["inlet_net_m3"]-h["outlet_out_m3"]+h["outlet_backflow_m3"]
                                             for h, *_ in steps),
                    dissipation_j=math.fsum(w["dt_s"]*w["dissipation_w"] for _, _, w, _ in steps),
                    implicit_damping_j=math.fsum(w["implicit_damping_j"] for _, _, w, _ in steps),
                    explicit_correction_j=math.fsum(w["explicit_correction_j"] for _, _, w, _ in steps),
                    peak_energy_error_j=max(w["identity_error_j"] for _, _, w, _ in steps), **work)

    return dict(**metadata, edge=case.edge, wall_strips=strips, target_m_s=case.target, ramp_s=case.ramp,
                offset_cells=offset, coverage=coverage(case, geometry, strips),
                startup=window(0, case.split), hold=window(case.split, len(loads)))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    args = parser.parse_args()
    try:
        print(json.dumps(analyse(args.directory), indent=2, allow_nan=False))
    except (OSError, ValueError, ArithmeticError, csv.Error) as exc:
        parser.error(str(exc))
