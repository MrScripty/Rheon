"""Compare physical refinement depths on a single uniform bracket grid.

Pass a reference run first, followed by one or more runs differing only
in depth. Each needs the strip checker's six files including response.csv.
The check compares tangential ownership patch by patch. Force changes
are signed, time-weighted differences from the reference in newtons.
"""

import argparse
import csv
import json
import math
from pathlib import Path

from bracket_patches import FACES
from bracket_pressure_balance import agree
from bracket_response import records, responses, strip_selection
from bracket_strips import SHARES, UNITS, analyse


TILES = 32
TARGETS = {"front": "−X 0.21", "inner": "+X 0.42", "tip": "+X 0.79"}
TANGENTS = {name: tuple(i for i in range(3) if i != axis)
            for (axis, _, _), (name, _) in FACES.items()}


def tile_areas():
    """Intersect each plane with the lattice, including the two L-shaped caps."""
    def width(i, bounds):
        return max(0., min((i+1)/TILES, bounds[1]) - max(i/TILES, bounds[0]))

    result = {}
    for name, rectangles in FACES.values():
        for u in range(TILES):
            for v in range(TILES):
                area = math.fsum(width(u, a)*width(v, b) for a, b in rectangles)
                if area:
                    result[name, u, v] = area
    return result


def patches(folder, edge):
    """Map units to the face lattice. Coverage checks these against every interval."""
    width = edge // TILES
    for row in records(folder/"units.csv", UNITS, numeric=False):
        cell = int(row["cell"])
        normals = [d for d in "xyz" if float(row["n"+d])]
        if len(normals) != 1 or not 0 <= cell < edge**3:
            raise ValueError("Invalid bracket wall normal or cell")
        normal = normals[0]
        sign = 1 if float(row["n"+normal]) > 0 else -1
        plane = round(float(row[normal+"_m"]), 2)
        face_id = "xyz".index(normal), sign, plane
        if face_id not in FACES:
            raise ValueError("Unknown bracket face")
        face = FACES[face_id][0]
        u, v = TANGENTS[face]
        key = (face, cell // edge**u % edge // width, cell // edge**v % edge // width)
        yield cell, normal, key, tuple(float(row[k]) for k in SHARES), float(row["area_m2"])


def columns(sites, edge):
    """Recover links per face and tangent from the two half-patch shares.

    Each finite, nonperiodic row has zero incoming links at its low end.
    At a cell the number of incident links is twice the component share.
    Subtracting the known incoming link uniquely identifies the next one.
    """
    # The triangulated mesh can split a complete supporting cell into
    # multiple patches. Count its shares only once, after adding the areas.
    cells = {}
    for cell, normal, key, fractions, area in sites:
        if any(fractions):
            parts = cells.setdefault(cell, (normal, key, fractions, []))
            if parts[:3] != (normal, key, fractions):
                raise ValueError(f"Contradictory strip site at cell {cell}")
            parts[3].append(area)
    incidence = {}
    for cell, (normal, key, fractions, areas) in cells.items():
        agree(math.fsum(areas), 1/edge**2, "Strip support area")
        for axis, share in enumerate(fractions):
            if share:
                site = key[0], axis, cell
                if "xyz"[axis] == normal or share not in (.5, 1.):
                    raise ValueError(f"Invalid support at {site}")
                incidence[site] = (int(2*share), key)
    links = {}
    for face, axis, cell in sorted(incidence):
        stride = edge**axis
        degree, key = incidence[face, axis, cell]
        outgoing = degree - int((face, axis, cell-stride) in links)
        if outgoing:
            neighbor = face, axis, cell+stride
            if outgoing != 1 or cell//stride % edge == edge-1 or neighbor not in incidence:
                raise ValueError(f"Unpaired strip at {face}, component {axis}, cell {cell}")
            links[face, axis, cell] = key, incidence[neighbor][1]
    return links


def affected(core, face, support, areas):
    """An intact column needs two complete tiles on a targeted face."""
    targeted = core in ("all", face[1].lower()) or TARGETS.get(core) == face
    if any(key not in areas for key in support):
        raise ValueError(f"Strip outside the bracket at {support}")
    return targeted and any(areas[key] != 1/TILES**2 for key in support)


def grading(folder, edge, method, strips):
    """Recover the coarsest contact on either tangent of each graded cell."""
    selection = strip_selection(method, strips)
    if selection.outer_strips is None:
        return {}, {}
    areas = tile_areas()
    reduced = {}
    count = 0
    for (face, axis, cell), support in columns(patches(folder, edge), edge).items():
        if affected(selection.core, face, support, areas):
            count += 1
            reduced[cell] = reduced[cell+edge**axis] = selection.outer_strips
    return dict(**selection.metadata(), reduced_columns=count), reduced


def check_distance(row, n, split, depth, first_layers=None):
    """Infer the wet part of a complete footprint from its signed plane."""
    axis = next(i for i, d in enumerate("xyz") if float(row["n"+d]))
    d = "xyz"[axis]
    cell = int(row["cell"]) // n**axis % n
    coord = n*float(row[d+"_m"])-cell
    wet = 1-coord if float(row["n"+d]) > 0 else coord
    if wet <= 0 or wet > 1+1e-10:
        raise ValueError("Invalid wet depth on a refined wall")
    available = (2+wet)/n
    if depth is not None and depth > available + 1e-12:
        raise ValueError("Requested depth exceeds a refined footprint")
    # A partial footprint can retain a coarser spacing from the fallback.
    if sum(float(row[key]) for key in SHARES) == 2:
        # A depth ending inside the first parent leaves an unsplit tail.
        # The minimum applies only to the refined length on a cut parent.
        length = min(wet/n, depth) if depth is not None else wet/n
        minimum = first_layers if first_layers and wet < 1-128*math.ulp(1.) else 1
        actual = float(row["normal_distance_m"])
        # A plane close to a rounding tie can fall on either side in
        # the original mass calculation and the reconstructed coordinates.
        counts = {max(minimum, math.floor(length*n*split + .5 + eps)) for eps in (-1e-10, 1e-10)}
        if not any(math.isclose(actual, length/(2*c), rel_tol=1e-10, abs_tol=1e-14) for c in counts):
            raise ValueError(f"First sample disagrees with depth at patch {row['patch']}")
    return available


def read(folder):
    run = analyse(folder)
    (n, method, split, _, offset), rows, depth = responses(folder/"response.csv")
    clock = [(r["time_s"], r["dt_s"]) for r in rows]
    model = (n, method.partition("@")[0], split, offset, run["target_m_s"], run["ramp_s"])
    grade, reduced = grading(folder, n, method, split)
    ownership = []
    lo, hi = math.inf, 0.
    for row in records(folder/"units.csv", UNITS, numeric=False):
        shares = tuple(float(row[key]) for key in SHARES)
        cell = int(row["cell"])
        ownership.append((cell, shares))
        if any(shares):
            reach = check_distance(row, n, reduced.get(cell, split), depth, grade.get("first_layers"))
            lo, hi = min(lo, reach), max(hi, reach)
    result = {"strip_depth_m": depth, "min_depth_m": lo if depth is None else depth,
              "max_depth_m": hi if depth is None else depth}
    if grade:
        result.update(grade, core=strip_selection(method, split).core)
    for name in ("startup", "hold"):
        window = run[name]
        result[name] = {key: value for key, value in window.items() if key.startswith("mean_")}
    return model, clock, ownership, result


def grade_settings(run):
    return {key: run[key] for key in ("core", "outer_strips", "first_layers", "reduced_columns") if key in run}


def compare(reference, folders):
    model, clock, sites, base = read(reference)
    seen = {base["strip_depth_m"]}
    runs = []
    for folder in folders:
        config, times, ownership, test = read(folder)
        if config != model or times != clock or grade_settings(test) != grade_settings(base):
            raise ValueError(f"Changed grid, method, subdivisions, placement or inlet clock in {folder}")
        if sites != ownership:
            raise ValueError(f"Changed patch coverage in {folder}")
        if test["strip_depth_m"] in seen:
            raise ValueError(f"Repeated depth in {folder}")
        seen.add(test["strip_depth_m"])
        for name in ("startup", "hold"):
            test[name+"_change"] = {k: v-base[name][k] for k, v in test[name].items()}
        runs.append(test)
    n, method, split, offset, target, ramp = model
    return dict(edge=n, wall_method=method, wall_strips=split, offset_cells=offset,
                target_m_s=target, ramp_s=ramp, patches=len(sites), reference=base, runs=runs, **grade_settings(base))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path)
    parser.add_argument("runs", nargs="+", type=Path)
    args = parser.parse_args()
    try:
        print(json.dumps(compare(args.reference, args.runs), indent=2, allow_nan=False))
    except (OSError, ValueError, ArithmeticError, csv.Error) as exc:
        parser.error(str(exc))
