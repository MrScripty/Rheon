"""Audit signed +X pressure response by originating bracket wall.

Supply one centred uniform run directory with history.csv, budget.csv,
viscous.csv, balance.csv, patches.csv, units.csv and sources.csv. The
four source terms are signed means in N over 6 to 12 ms. The primary
strip response includes the direct wall link. Total source response is
fallback + primary + transverse. Pressure and shear are separate direct
surface loads on the same face or tile.
"""

import argparse
import csv
import json
import math
from pathlib import Path

from bracket_depth import TANGENTS, TARGETS, TILES, patches
from bracket_patches import AREAS
from bracket_pressure_balance import agree
from bracket_pressure_tiles import END, START, inputs, integrate
from bracket_response import strip_selection


TERMS = ("fallback_n", "wall_n", "primary_n", "transverse_n")
HEADER = ("step", "time_s", "dt_s", "edge", "core", "columns", "excluded",
          "conflicts", "patch", "cell", *TERMS, "normal_transverse_n")


def support(folder, edge, core, tiles, count):
    """Join verified patch IDs and cell indices to fixed wall coverage."""
    sites, areas = [], []
    for i, (cell, normal, key, fractions, area) in enumerate(patches(folder, edge)):
        face = key[0]
        shares = math.fsum(fractions)
        if core in ("all", normal) or TARGETS.get(core) == face:
            if shares and not math.isclose(tiles[key].area_m2, 1/TILES**2, rel_tol=1e-10):
                raise ValueError(f"Retained strip on an incomplete core tile at patch {i}")
        sites.append((str(i), str(cell), normal, shares, key))
        areas.append(area*shares)
    # Each column covers two half patches of its own tangent component.
    columns = math.fsum(areas)*edge**2
    if len(sites) != count or not math.isclose(columns, round(columns), rel_tol=1e-9):
        raise ValueError("Inconsistent patch or strip column count in units.csv")
    return sites, round(columns)


def configuration(row, edge, core, columns):
    excluded, conflicts = map(int, row[6:8])
    # Even discarded columns require two complete half footprints.
    limit = 2*edge**2*math.fsum(AREAS.values())
    if (columns <= 0 or excluded < 0 or conflicts < 0 or conflicts == 1
            or columns+excluded+conflicts > limit or (excluded and (core == "full" or "#outer=" in core))):
        raise ValueError("Invalid strip column, exclusion or conflict count")
    return [str(edge), core, str(columns), str(excluded), str(conflicts)]


def sources(folder, edge, core, columns, sites, rows, split, impulses):
    """Keep only one interval's signed terms for independent normal sums."""
    metadata = None
    with (folder/"sources.csv").open(encoding="utf-8", newline="") as stream:
        reader = csv.reader(stream, strict=True)
        if tuple(next(reader, ())) != HEADER:
            raise ValueError("Expected the wall source schema in sources.csv")
        for step, ref in enumerate(rows, 1):
            clock = (ref["time_s"], ref["dt_s"])
            weight = clock[1] if step > split else 0.
            terms = {d: ([], [], [], []) for d in "xyz"}
            normal_total = {}
            for index, cell, axis, shares, key in sites:
                row = next(reader, ())
                if len(row) != len(HEADER):
                    raise ValueError(f"Missing or malformed source at step {step}, patch {index}")
                if metadata is None:
                    metadata = configuration(row, edge, core, columns)
                if row[0] != str(step) or (float(row[1]), float(row[2])) != clock:
                    raise ValueError(f"Source clock mismatch at step {step}, patch {index}")
                if row[3:8] != metadata:
                    raise ValueError(f"Source grid, core or counts disagree at step {step}, patch {index}")
                if row[8] != index or row[9] != cell:
                    raise ValueError(f"Source patch or cell mismatch at step {step}, patch {index}")
                values = tuple(map(float, row[10:]))
                if not all(map(math.isfinite, values)):
                    raise ValueError(f"Nonfinite wall source at step {step}, patch {index}")
                if shares == 2 and values[0]:
                    raise ValueError(f"Fallback on a fully refined patch at step {step}, patch {index}")
                if not shares and any(values[1:4]):
                    raise ValueError(f"Strip source on an uncovered patch at step {step}, patch {index}")
                if normal_total.setdefault(axis, values[4]) != values[4]:
                    raise ValueError(f"Inconsistent transverse total for {axis} at step {step}")
                # Compensate impulses on each physical tile across intervals
                # and patch fragments, keeping memory independent of duration.
                totals, lost = impulses[key]
                for j, parts in enumerate(terms[axis]):
                    parts.append(values[j])
                    if weight:
                        increment = weight*values[j] - lost[j]
                        updated = totals[j] + increment
                        lost[j] = (updated-totals[j]) - increment
                        totals[j] = updated
            for d, columns_by_term in terms.items():
                fallback, wall, primary, transverse = map(math.fsum, columns_by_term)
                label = f"{d} at step {step}"
                agree(fallback, ref[f"fallback_{d}_n"], "Fallback "+label)
                agree(wall, ref[f"strip_wall_{d}_n"], "Strip wall "+label)
                agree(primary+transverse, ref[f"strip_{d}_n"], "Strip response "+label)
                agree(transverse, normal_total[d], "Transverse response "+label)
        if next(reader, None) is not None:
            raise ValueError("Trailing rows in sources.csv")
    return int(metadata[3]), int(metadata[4])


def loads(terms):
    fallback, _, primary, transverse = terms
    if not all(map(math.isfinite, terms)):
        raise ValueError("Nonfinite mean wall response")
    return dict(zip(TERMS, terms), strip_n=primary+transverse,
                total_n=math.fsum((fallback, primary, transverse)))


def analyse(folder):
    folder = Path(folder)
    if not (folder/"viscous.csv").is_file():
        raise ValueError("Missing viscous.csv for wall sources")
    edge, controls, data = inputs(folder)
    case, rows, count, strips, *_ = data
    method = controls["wall_method"]
    selection = strip_selection(method, strips)
    label = method.partition("#core=")[2] or "full"
    core = selection.core
    tiles = integrate(*data)
    # Grading retains every column, including those on partial tiles.
    sites, columns = support(folder, edge, core if selection.outer_strips is None else "full", tiles, count)
    impulses = {key: ([0.]*4, [0.]*4) for key in tiles}
    excluded, conflicts = sources(folder, edge, label, columns, sites, rows, case.split, impulses)
    duration = math.fsum(r["dt_s"] for r in rows[case.split:])
    output = []
    for key, tile in sorted(tiles.items()):
        face, i, j = key
        u, v = TANGENTS[face]
        values = loads([x/duration for x in impulses[key][0]])
        output.append(dict(face=face, axis_u="xyz"[u], axis_v="xyz"[v], tile_u=i, tile_v=j,
                           area_m2=tile.area_m2, refined_area_m2=tile.refined_area_m2,
                           pressure_n=tile.pressure, shear_n=tile.shear, **values))
    faces = {}
    for face in ("Total", *AREAS):
        parts = [t for t in output if face == "Total" or t["face"] == face]
        sums = {k: math.fsum(t[k] for t in parts) for k in
                ("area_m2", "refined_area_m2", "pressure_n", "shear_n")}
        values = loads([math.fsum(t[k] for t in parts) for k in TERMS])
        faces[face] = dict(**sums, **values)
    return dict(edge=edge, core=core, columns=columns, excluded=excluded, conflicts=conflicts,
                patches=count, wall_strips=strips, **controls, start_s=START, end_s=END,
                duration_s=duration, tile_width_m=1/TILES, faces=faces, tiles=output)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    args = parser.parse_args()
    try:
        print(json.dumps(analyse(args.directory), ensure_ascii=False, allow_nan=False, indent=2))
    except (OSError, ValueError, ArithmeticError, csv.Error) as error:
        parser.error(str(error))
