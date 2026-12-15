"""Audit the whole bracket pressure reaction and its velocity-stage response.

Supply a uniform integrated ramp folder with balance.csv, history.csv and
budget.csv. If present, viscous.csv and patches.csv are checked as well.
Use --compare FINE for a controlled change of voxel density.
The applied reaction is signed from fluid to solid. The pressure estimates
are alternatives on one field. Regional forces depend on the pressure gauge.
"""

import argparse
import json
import math
from pathlib import Path

from bracket_response import (AREAS, RESPONSE, graded_spacing, intervals, patches,
                              read_loads, responses, strip_selection, window)


REGIONS = ("refined", "mixed", "unrefined")
GROUPS = ("total", *REGIONS)
METHODS = ("cell", "linear", "quadratic", "applied")
GEOMETRY = ("patches", "area_m2", "quadratic_area_m2")
FORCES = tuple(f"{m}_{axis}_n" for m in METHODS for axis in "xyz")
BALANCE = (*RESPONSE, *(f"{g}_{k}" for g in GROUPS for k in (*GEOMETRY, *FORCES)))


def agree(measured, reference, label):
    if not math.isclose(measured, reference, rel_tol=2e-11, abs_tol=2e-13):
        raise ValueError(f"{label} disagrees ({measured} vs {reference})")


def check_groups(r, first, strips):
    for g in GROUPS:
        count, area, covered = (r[f"{g}_{k}"] for k in GEOMETRY)
        if (not count.is_integer() or count < 0 or not 0 <= covered <= area
                or (count == 0) != (area == 0) or (not strips and g in REGIONS[:2] and count)):
            raise ValueError(f"Invalid {g} coverage at step {int(r['step'])}")
        if any(r[f"{g}_{k}"] != first[f"{g}_{k}"] for k in GEOMETRY):
            raise ValueError(f"Changing {g} geometry")
        if not count and any(r[f"{g}_{k}"] for k in FORCES):
            raise ValueError(f"Force on empty {g} group")
        if not covered and any(r[f"{g}_linear_{d}_n"] != r[f"{g}_quadratic_{d}_n"] for d in "xyz"):
            raise ValueError(f"Missing linear fallback for {g}")
    if r["patches"] != r["total_patches"]:
        raise ValueError("Response patch count disagrees with total")
    agree(r["total_area_m2"], math.fsum(AREAS.values()), "Bracket area")
    for k in (*GEOMETRY, *FORCES):
        agree(r["total_"+k], math.fsum(r[f"{g}_{k}"] for g in REGIONS), f"Regional sum of {k}")


def check_patches(case, rows, strips, offset):
    if strips:
        loads, geometry = patches(case, strips, offset)
    else:
        geometry = []
        loads = read_loads(case, shift=tuple(v/case.edge for v in offset), geometry=geometry)
    if len(geometry) != rows[0]["patches"]:
        raise ValueError("Whole-object patch count disagrees with geometry")
    for step, row in zip(loads, rows, strict=True):
        agree(row["cell_force_n"], math.fsum(face[0] for face in step.values()), "Cell patch load")


def summarize(rows, start):
    response = window(rows, start)
    duration = response["duration_s"]

    def mean(k):
        return math.fsum(r["dt_s"]*r[k] for r in rows)/duration

    groups = {
        g: {m: [mean(f"{g}_{m}_{d}_n") for d in "xyz"] for m in METHODS}
        for g in GROUPS
    }
    strip_internal = response["mean_strip_subset_by_normal_n"]["total"] - response["mean_strip_wall_by_normal_n"]["total"]
    bulk = response["mean_bulk_and_internal_n"] - strip_internal
    shear = mean("shear_n")
    return dict(**response, mean_pressure_n=groups, mean_strip_internal_n=strip_internal,
                mean_bulk_n=bulk, mean_shear_n=shear,
                mean_surface_drag_n=groups["total"]["linear"][0]+shear,
                peak_abs_momentum_difference_n=max(abs(r["difference_n"]) for r in rows))


def analyse(folder):
    (n, method, strips, count, offset), rows, depth = responses(folder/"balance.csv", columns=BALANCE)
    case = intervals(folder, rows, n, method, strips)
    h = case.history
    for i, r in enumerate(rows):
        check_groups(r, rows[0], strips)
        agree(r["force_n"], r["total_applied_x_n"], "Applied response")
        agree(r["cell_force_n"], r["total_cell_x_n"], "Cell response")
        agree(r["total_linear_x_n"], h["pressure"][i], "Linear surface force")
        agree(r["force_n"], h["applied"][i], "Momentum reaction")
        r["difference_n"] = r["force_n"] - h["applied"][i]
        r["shear_n"] = h["viscous"][i]
        r["reconstruction_n"] = r["force_n"] - r["cell_force_n"]
    if case.path.exists():
        check_patches(case, rows, strips, offset)
    coverage = {g: {k: rows[0][f"{g}_{k}"] for k in GEOMETRY} for g in GROUPS}
    return dict(edge=n, offset_cells=offset, wall_method=method, wall_strips=strips, patches=count,
                intervals_s=list(zip(h["time"], h["dt"], strict=True)),
                strip_depth_m=depth, target_m_s=case.target, ramp_s=case.ramp, coverage=coverage,
                startup=summarize(rows[:case.split], 0.),
                hold=summarize(rows[case.split:], rows[case.split-1]["time_s"]),
                **strip_selection(method, strips).metadata())


def compare(coarse, fine):
    """Require the same physical bracket, accepted clock and nominal wall spacing."""
    n, m = coarse["edge"], fine["edge"]
    if m <= n:
        raise ValueError("Expected a finer second grid")
    for key in ("strip_depth_m", "target_m_s", "ramp_s", "intervals_s"):
        if coarse[key] != fine[key]:
            raise ValueError(f"Changed {key} in density comparison")
    if coarse["wall_method"].partition("#outer=")[0] != fine["wall_method"].partition("#outer=")[0]:
        raise ValueError("Changed wall_method in density comparison")
    grade = graded_spacing(coarse["wall_method"], n, coarse["wall_strips"])
    if grade != graded_spacing(fine["wall_method"], m, fine["wall_strips"]):
        raise ValueError("Changed outer layer spacing or first-layer minimum in density comparison")
    # A fixed number of layers per parent refines the wall grid as well.
    # Keep that separate from the change in bulk resolution.
    layers = n*coarse["wall_strips"]
    if layers != m*fine["wall_strips"] or (layers and coarse["strip_depth_m"] is None):
        raise ValueError("Use a common nominal layer spacing and physical strip depth")
    offsets = tuple(zip(coarse["offset_cells"], fine["offset_cells"], strict=True))
    if any(not math.isclose(a/n, b/m, rel_tol=1e-13) for a, b in offsets):
        raise ValueError("Bracket translation in metres changed")

    # Every rectangular face plane of the bracket in hundredths of a metre.
    planes = ((21, 42, 79), (21, 42, 79), (28, 72))
    shifts = [(m-n)*k/100 + b-a for (a, b), coords in zip(offsets, planes, strict=True)
              for k in coords]
    same_phase = all(abs(v-round(v)) < 1.e-12 for v in shifts)

    def change(period):
        a, b = coarse[period], fine[period]
        delta = {k: b[k]-a[k] for k in ("mean_surface_drag_n", "mean_shear_n", "mean_force_n",
                                        "mean_wall_n", "mean_strip_internal_n", "mean_bulk_n",
                                        "mean_residual_n", "mean_prescribed_n")}
        delta["mean_pressure_x_n"] = {
            k: b["mean_pressure_n"]["total"][k][0]-a["mean_pressure_n"]["total"][k][0]
            for k in METHODS
        }
        delta["mean_stage_n"] = {
            k: b["mean_stage_n"][k]["total"]-a["mean_stage_n"][k]["total"]
            for k in a["mean_stage_n"]
        }
        return delta

    return dict(coarse_edge=n, fine_edge=m, same_face_positions_within_cells=same_phase,
                nominal_layers_per_m=layers, fine_minus_coarse={k: change(k) for k in ("startup", "hold")},
                **grade)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--compare", type=Path, metavar="FINE")
    args = parser.parse_args()
    result = analyse(args.directory)
    if args.compare:
        result = compare(result, analyse(args.compare))
    print(json.dumps(result, indent=2, allow_nan=False))
