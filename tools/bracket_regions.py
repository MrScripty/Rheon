"""Check wall regions for a uniform bracket ramp from rest to 6 ms, held to 12 ms.

Read regions.csv beside response.csv, history.csv, budget.csv and patches.csv.
Area counts each tangential component separately. Shear is force on the solid.
Pressure is the contribution of that shear to the upstream +X pressure force.
Signed impulses and time-weighted means use the accepted interval widths.
"""

import argparse
import csv
import json
import math
from pathlib import Path

from bracket_patches import AREAS, FACES
from bracket_response import CLOCK_AND_WALL, read_run
from bracket_startup import same_time


REGIONS = ("refined", "edge", "margin", "conflict", "other")
GROUPS = tuple((d, name) for d in "xyz" for name in REGIONS)
FORCES = ("shear_x_n", "shear_y_n", "shear_z_n", "pressure_n")
HEADER = (*CLOCK_AND_WALL, "normal", "region", "area_m2", *FORCES)
# Each wall patch has two tangential directions. Both normal signs count.
COMPONENT_AREA = {
    d: 2*math.fsum(AREAS[name] for (a, _, _), (name, _) in FACES.items() if a == axis)
    for axis, d in enumerate("xyz")
}


def region_row(reader, response, method, group, areas):
    normal, region = group
    row = next(reader, ())
    where = f"{normal} {region} at step {int(response['step'])}"
    if len(row) != len(HEADER):
        raise ValueError(f"Missing or malformed region row for {where}")
    values = dict(zip(HEADER, row))
    if (values.pop("normal"), values.pop("region")) != group:
        raise ValueError(f"Expected wall region {where}")
    if values.pop("wall_method") != method:
        raise ValueError(f"Wrong wall method for {where}")
    numbers = {k: float(v) for k, v in values.items()}
    if not all(map(math.isfinite, numbers.values())):
        raise ValueError(f"Nonfinite value for {where}")
    if any(numbers[k] != response[k] for k in CLOCK_AND_WALL if k != "wall_method"):
        raise ValueError(f"Clock, grid or placement mismatch for {where}")
    area = numbers["area_m2"]
    if area < 0 or area != areas.setdefault(group, area):
        raise ValueError(f"Negative or changing area for {where}")
    family = method.partition("@")[0].removesuffix("-forced")
    if family in ("edge-strip", "tapered-strip") and region == "margin" and area:
        raise ValueError(f"Unexpected {family} margin for {where}")
    # All candidates, including disputed or margin columns, occupy two
    # complete half footprints. Edge and other pieces may be fractional.
    if region in ("refined", "conflict", "margin"):
        columns = area * response["edge"]**2
        if not math.isclose(columns, round(columns), rel_tol=1e-9):
            raise ValueError(f"Incomplete strip footprints for {where}")
    if numbers[f"shear_{normal}_n"]:
        raise ValueError(f"Non-tangential shear for {where}")
    if not area and any(numbers[k] for k in FORCES):
        raise ValueError(f"Force on empty wall region for {where}")
    return numbers


def check_partition(rows, response, shear):
    def check(value, expected, name):
        if not math.isclose(value, expected, rel_tol=1e-10, abs_tol=1e-14):
            raise ValueError(f"Inconsistent {name} on {d}-normal walls at step {int(response['step'])}")

    for d, patch_sum in zip("xyz", shear, strict=True):
        parts = [rows[d, name] for name in REGIONS]
        check(math.fsum(r["area_m2"] for r in parts), COMPONENT_AREA[d], "component area")
        for k, force in zip(FORCES[:3], patch_sum, strict=True):
            check(math.fsum(r[k] for r in parts), force, k)
        check(parts[0]["pressure_n"], response[f"strip_wall_{d}_n"], "refined pressure")
        check(math.fsum(r["pressure_n"] for r in parts[1:]), response[f"fallback_{d}_n"],
              "fallback pressure")


def window(reader, method, responses, shear, areas, start):
    terms = {group: {k: [] for k in FORCES} for group in GROUPS}
    for response, patch_sum in zip(responses, shear, strict=True):
        rows = {g: region_row(reader, response, method, g, areas) for g in GROUPS}
        check_partition(rows, response, patch_sum)
        for group, row in rows.items():
            for k in FORCES:
                terms[group][k].append(row[k]*response["dt_s"])
    duration = math.fsum(r["dt_s"] for r in responses)

    def summary(normal=None, region=None):
        groups = [(d, r) for d, r in GROUPS if normal in (None, d) and region in (None, r)]
        impulse = {k: math.fsum(v for g in groups for v in terms[g][k]) for k in FORCES}
        shear_ns = {d: impulse[f"shear_{d}_n"] for d in "xyz"}
        return dict(area_m2=math.fsum(areas[g] for g in groups),
                    mean_shear_n={d: v/duration for d, v in shear_ns.items()},
                    shear_impulse_ns=shear_ns, mean_pressure_n=impulse["pressure_n"]/duration,
                    pressure_impulse_ns=impulse["pressure_n"])

    by_normal = {d: {r: summary(d, r) for r in REGIONS} for d in "xyz"}
    for d in by_normal:
        by_normal[d]["total"] = summary(normal=d)
    return dict(start_s=start, end_s=responses[-1]["time_s"], duration_s=duration, steps=len(responses),
                by_normal=by_normal, by_region={r: summary(region=r) for r in REGIONS}, total=summary())


def analyse(folder):
    shear = []
    metadata, responses, split = read_run(folder, shear_by_normal=shear)
    if not same_time(metadata["ramp_s"], .006) or not same_time(responses[-1]["time_s"], .012):
        raise ValueError("Expected a 6 ms ramp and 12 ms end time")
    areas = {}
    with (folder/"regions.csv").open(encoding="utf-8", newline="") as source:
        reader = csv.reader(source, strict=True)
        if tuple(next(reader, ())) != HEADER:
            raise ValueError("Expected the wall region schema in regions.csv")
        method = metadata["wall_method"]
        startup = window(reader, method, responses[:split], shear[:split], areas, 0.)
        hold = window(reader, method, responses[split:], shear[split:], areas, startup["end_s"])
        if next(reader, None) is not None:
            raise ValueError("Trailing rows in regions.csv")
    return dict(**metadata, area_basis="tangential_component", startup=startup, hold=hold)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    args = parser.parse_args()
    try:
        print(json.dumps(analyse(args.directory), indent=2, allow_nan=False))
    except (ValueError, OSError, ArithmeticError, csv.Error) as exc:
        parser.error(str(exc))
