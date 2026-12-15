"""Compare signed +X surface loads on fixed 1/32 m bracket tiles from 6 to 12 ms.

Pass two or more centred uniform run folders, in increasing cells/m. Each
needs patches.csv, units.csv, history.csv, budget.csv and balance.csv.
The interior contains only complete tiles with both tangents refined on
every contributing patch on every supplied grid. All others are transition
tiles. The intersection therefore depends on the full set of runs.
Graded runs must match both nominal layer spacings and the first-layer minimum. Their
wall labels, outer counts and reduced column counts follow the edge order.

The pressure is the reconstructed surface pressure at the common outlet
gauge. Shear uses the interval loads, never the final wall-unit snapshot.
All forces are contributions in newtons, without normalizing by tile area.
"""

import argparse
import csv
from dataclasses import dataclass
import json
import math
from pathlib import Path
import sys

from bracket_depth import TANGENTS, TILES, check_distance, grading, tile_areas
from bracket_patches import AREAS, HEADER, step_loads, translated_faces
from bracket_pressure_balance import BALANCE, REGIONS, agree, check_groups
from bracket_response import graded_spacing, intervals, records, responses, strip_selection
from bracket_startup import same_time
from bracket_strips import SHARES, UNITS, coverage


START, END = .006, .012


@dataclass
class Tile:
    area_m2: float = 0.
    refined_area_m2: float = 0.
    fully_refined: bool = True
    pressure: float = 0.
    shear: float = 0.


def layout(case, geometry, strips, depth, first, reduced=None):
    """Bind each patch to its physical tile and its own grid's coverage group."""
    # This verifies the endpoint clock, cell, centroid, normal, area,
    # wall stencil and fractions against the first accepted patch export.
    coverage(case, geometry, strips)
    if reduced is None:
        _, reduced = grading(case.path.parent, case.edge, case.method, strips)
    units = records(case.path.with_name("units.csv"), UNITS, numeric=False)
    tiles, mapping, shares = {}, [], {}
    regions = {g: [] for g in REGIONS}
    n = case.edge
    span = n // TILES
    minimum = strip_selection(case.method, strips).first_layers
    for (cell, _, face, _, area), row in zip(geometry, units, strict=True):
        fractions = tuple(float(row[k]) for k in SHARES)
        if shares.setdefault(cell, fractions) != fractions:
            raise ValueError(f"Strip fractions disagree within cell {cell}")
        if any(fractions):
            check_distance(row, n, reduced.get(cell, strips), depth, minimum)
        group = {0.: "unrefined", 2.: "refined"}.get(sum(fractions), "mixed")
        regions[group].append(area)
        # Tangential cell indices nest exactly. Use them even for very
        # small fragments whose printed centroid can round to a tile edge.
        ijk = (cell % n, cell // n % n, cell // (n*n))
        u, v = TANGENTS[face]
        key = face, ijk[u] // span, ijk[v] // span
        tile = tiles.setdefault(key, Tile())
        tile.area_m2 += area
        if group == "refined":
            tile.refined_area_m2 += area
        else:
            tile.fully_refined = False
        mapping.append((tile, group))
    for group, areas in regions.items():
        if len(areas) != first[group+"_patches"]:
            raise ValueError(f"{group} patch count disagrees with units")
        agree(math.fsum(areas), first[group+"_area_m2"], group+" area")
    expected = tile_areas()
    if tiles.keys() != expected.keys():
        raise ValueError("Incomplete physical tile coverage")
    for key, area in expected.items():
        agree(tiles[key].area_m2, area, f"Tile area {key}")
        tiles[key].fully_refined &= area == 1/TILES**2
    return tiles, mapping


def patch_rows(reader, step, count, strips, geometry, loads):
    """Let step_loads check each row and register its geometry before using it."""
    for index in range(count):
        row = next(reader, ())
        if len(row) != len(HEADER)+1 or row[0] != str(step) or row[-1] != str(strips):
            raise ValueError(f"Missing or inconsistent patch at step {step}, patch {index}")
        yield row[:-1]
        _, shape, _, _, area = geometry[index]
        ax = shape[3]
        loads.append((-ax*float(row[11]), area*float(row[13]), -ax*float(row[12])))


def accumulate(mapping, loads, row, dt):
    """Cross-check both pressure samples by coverage on each accepted step."""
    groups = {g: ([], []) for g in REGIONS}
    for (tile, group), (pressure, shear, cell) in zip(mapping, loads, strict=True):
        groups[group][0].append(pressure)
        groups[group][1].append(cell)
        tile.pressure += dt*pressure
        tile.shear += dt*shear
    for group, (pressure, cell) in groups.items():
        agree(math.fsum(pressure), row[group+"_linear_x_n"], group+" patch pressure")
        agree(math.fsum(cell), row[group+"_cell_x_n"], group+" cell pressure")


def integrate(case, rows, count, strips, depth, reduced=None):
    """Keep one interval of patch loads, the invariant geometry and tile sums."""
    faces = translated_faces(case.edge, (0., 0., 0.))
    geometry = []
    with case.path.open(encoding="utf-8", newline="") as stream:
        reader = csv.reader(stream, strict=True)
        if tuple(next(reader, ())) != (*HEADER, "wall_strips"):
            raise ValueError(f"Expected interval wall-strip patches in {case.path}")
        for step, row in enumerate(rows, 1):
            loads = []
            patches = patch_rows(reader, step, count, strips, geometry, loads)
            # Checks cell areas, all face areas, sampling times, fixed
            # geometry and signed pressure and shear against history.csv.
            step_loads(case, step, patches, geometry, faces)
            if step == 1:
                tiles, mapping = layout(case, geometry, strips, depth, row, reduced)
            accumulate(mapping, loads, row, row["dt_s"] if step > case.split else 0.)
        if next(reader, None) is not None:
            raise ValueError(f"Unexpected extra patches in {case.path}")

    h = case.history
    hold = range(case.split, len(rows))
    duration = math.fsum(h["dt"][i] for i in hold)
    for tile in tiles.values():
        tile.pressure /= duration
        tile.shear /= duration
    for term, total in (("pressure", "pressure"), ("shear", "viscous")):
        reference = math.fsum(h["dt"][i]*h[total][i] for i in hold)/duration
        agree(math.fsum(getattr(tile, term) for tile in tiles.values()), reference, term+" sum")
    return tiles


def inputs(folder):
    (edge, method, strips, count, offset), rows, depth = responses(folder/"balance.csv", columns=BALANCE)
    if edge % TILES or any(offset) or depth is None:
        raise ValueError("Use centred grids divisible by 32 with a fixed physical strip depth")
    case = intervals(folder, rows, edge, method, strips)
    h = case.history
    if not same_time(case.ramp, START) or not same_time(h["time"][-1], END):
        raise ValueError("Expected a 6 ms ramp and 12 ms end time")
    for i, row in enumerate(rows):
        check_groups(row, rows[0], strips)
        agree(row["force_n"], row["total_applied_x_n"], "Applied response")
        agree(row["force_n"], h["applied"][i], "Momentum reaction")
        agree(row["cell_force_n"], row["total_cell_x_n"], "Cell pressure")
        agree(row["total_linear_x_n"], h["pressure"][i], "Surface pressure")
    controls = dict(wall_method=method, strip_depth_m=depth, nominal_layers_per_m=edge*strips,
                    target_m_s=case.target, ramp_s=case.ramp, hold_steps=len(rows)-case.split,
                    intervals_s=list(zip(h["time"], h["dt"], strict=True)))
    grade, reduced = grading(folder, edge, method, strips)
    data = (case, rows, count, strips, depth)
    if grade:
        controls.update(grade)
        data += (reduced,)
    return edge, controls, data


def forces(pressure, shear):
    return dict(mean_pressure_x_n=pressure, mean_shear_x_n=shear, mean_drag_x_n=pressure+shear)


def summarize(keys, grids):
    means = []
    for edge, tiles in grids.items():
        pressure = math.fsum(tiles[k].pressure for k in keys)
        shear = math.fsum(tiles[k].shear for k in keys)
        means.append(dict(edge=edge, **forces(pressure, shear)))
    pairs = list(zip(means, means[1:]))
    if len(means) > 2:
        pairs.append((means[0], means[-1]))
    changes = []
    for a, b in pairs:
        low, high = grids[a["edge"]], grids[b["edge"]]
        change = dict(coarse_edge=a["edge"], fine_edge=b["edge"])
        for name in ("pressure", "shear", "drag"):
            field = f"mean_{name}_x_n"
            change[f"delta_{name}_x_n"] = b[field]-a[field]
        for name in ("pressure", "shear"):
            change[f"sum_abs_delta_{name}_x_n"] = math.fsum(
                abs(getattr(high[k], name)-getattr(low[k], name)) for k in keys)
        changes.append(change)
    first = next(iter(grids.values()))
    return dict(tiles=len(keys), area_m2=math.fsum(first[k].area_m2 for k in keys),
                means=means, changes=changes)


def tile_rows(grids, interior):
    for edge, tiles in grids.items():
        for key, tile in sorted(tiles.items()):
            face, i, j = key
            u, v = TANGENTS[face]
            yield dict(edge=edge, face=face, axis_u="xyz"[u], axis_v="xyz"[v],
                       tile_u=i, tile_v=j, area_m2=tile.area_m2, refined_area_m2=tile.refined_area_m2,
                       fully_refined=tile.fully_refined, region="interior" if key in interior else "transition",
                       **forces(tile.pressure, tile.shear))


def compare(folders, *, include_tiles=False):
    """Use the same physical partition for every pair, including first to last."""
    runs = {}
    grades = []
    reference = None
    for folder in folders:
        edge, controls, data = inputs(Path(folder))
        if "outer_strips" in controls:
            # Like the inner count, compare the physical spacing rather than
            # the subdivisions per voxel. Keep exact labels in edge order.
            outer = controls.pop("outer_strips")
            grades.append((controls["wall_method"], outer, controls.pop("reduced_columns")))
            controls.update(graded_spacing(controls["wall_method"], edge, data[3]))
            controls["wall_method"] = controls["wall_method"].partition("#outer=")[0]
        if reference is None:
            reference = controls
        else:
            if edge <= max(runs):
                raise ValueError("Supply distinct grids in increasing order")
            if controls.keys() != reference.keys():
                raise ValueError("Changed outer strip selection or first-layer minimum")
            for key, value in reference.items():
                if controls[key] != value:
                    raise ValueError(f"Changed {key} in {folder}")
        runs[edge] = data
    if len(runs) < 2:
        raise ValueError("Supply at least two grid densities")
    # Compare the lightweight sidecars before streaming the patch archives.
    grids = {edge: integrate(*data) for edge, data in runs.items()}
    keys = sorted(next(iter(grids.values())))
    interior = {k for k in keys if all(grid[k].fully_refined for grid in grids.values())}
    faces = {}
    for name in ("Total", *AREAS):
        selected = [k for k in keys if name == "Total" or k[0] == name]
        faces[name] = dict(total=summarize(selected, grids),
                           interior=summarize([k for k in selected if k in interior], grids),
                           transition=summarize([k for k in selected if k not in interior], grids))
    result = dict(**reference, edges=list(grids), start_s=START, end_s=END, tile_width_m=1/TILES, faces=faces)
    if grades:
        result["wall_method"], result["outer_strips"], result["reduced_columns"] = map(list, zip(*grades))
    if include_tiles:
        result["tiles"] = list(tile_rows(grids, interior))
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folders", nargs="+", type=Path)
    parser.add_argument("--tiles", action="store_true", help="Write per-grid tile CSV instead of JSON")
    args = parser.parse_args()
    try:
        result = compare(args.folders, include_tiles=args.tiles)
        if args.tiles:
            writer = csv.DictWriter(sys.stdout, result["tiles"][0].keys(), lineterminator="\n")
            writer.writeheader()
            writer.writerows(result["tiles"])
        else:
            print(json.dumps(result, ensure_ascii=False, allow_nan=False, indent=2))
    except (OSError, ValueError, ArithmeticError, csv.Error) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
