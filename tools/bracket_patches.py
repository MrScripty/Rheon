"""Attribute a change in +X drag to the faces of the uniform open bracket.

Supply two EDGE=NAME.patches.csv exports, each next to its NAME.history.csv
and NAME.budget.csv. Only the grid may differ. Changes are second minus first.
"""

import argparse
import csv
from dataclasses import dataclass
import io
from itertools import groupby
import json
import math
from pathlib import Path

from bracket_startup import budget_method, read_budget, same_time
from compare_bracket_walls import read_history


HEADER = ("step", "time_s", "dt_s", "patch", "cell", "x_m", "y_m", "z_m",
          "ax_m2", "ay_m2", "az_m2", "pressure_pa", "cell_pressure_pa",
          "shear_x_pa", "shear_y_pa", "shear_z_pa")

# examples/scenes/cut-bracket.obj. Key by outward normal axis, sign and
# position. The two remaining coordinates run in increasing axis order.
FULL, SHORT, INNER, DEPTH = (.21, .79), (.21, .42), (.42, .79), (.28, .72)
CAP = ((FULL, SHORT), (SHORT, INNER))  # union for coverage, never split loads
FACES = {
    (0, -1, .21): ("−X 0.21", ((FULL, DEPTH),)),
    (0,  1, .42): ("+X 0.42", ((INNER, DEPTH),)),
    (0,  1, .79): ("+X 0.79", ((SHORT, DEPTH),)),
    (1, -1, .21): ("−Y 0.21", ((FULL, DEPTH),)),
    (1,  1, .42): ("+Y 0.42", ((INNER, DEPTH),)),
    (1,  1, .79): ("+Y 0.79", ((SHORT, DEPTH),)),
    (2, -1, .28): ("−Z 0.28", CAP),
    (2,  1, .72): ("+Z 0.72", CAP),
}
AREAS = {name: math.fsum((b-a)*(d-c) for (a, b), (c, d) in rectangles)
         for name, rectangles in FACES.values()}
COMPONENTS = ("cell_pressure", "reconstruction", "pressure", "viscous", "drag")


@dataclass
class Case:
    path: Path
    edge: int
    method: str
    target: float
    ramp: float
    integrated: bool
    history: dict
    split: int


def read_case(spec, split):
    edge, filename = spec.split("=", 1)
    n, path = int(edge), Path(filename)
    if not 8 <= n <= 256 or not path.name.endswith(".patches.csv"):
        raise ValueError("Supply EDGE=NAME.patches.csv with an edge from 8 to 256")
    wall = path.with_suffix("").with_suffix(".csv")
    budget = wall.with_suffix(".budget.csv")
    # Only the small sidecars are revisited. The interval loads themselves
    # have no endpoint snapshot, so take the clock from the momentum budget.
    with budget.open(encoding="utf-8", newline="") as stream:
        rows = csv.DictReader(stream, strict=True)
        last = next(rows, None)
        if not last:
            raise ValueError(f"{budget} has no accepted steps")
        method = budget_method(last)
        for count, last in enumerate(rows, 2):
            if count > 32768:
                raise ValueError(f"{budget} exceeds the history step limit")
        history = read_history(wall, float(last["time_s"]))
    if "transport" not in history or any(history["expanded"]):
        raise ValueError(f"{path} requires a uniform inlet run without growth")
    target, ramp, integrated, _ = read_budget(budget, history, method, n)
    mid = [i+1 for i, t in enumerate(history["time"]) if same_time(t, split)]
    if len(mid) != 1 or mid[0] == len(history["time"]):
        raise ValueError(f"{path} needs one interior accepted sample at the split")
    if ramp > split and not same_time(split, ramp):
        raise ValueError(f"{path} has a ramp extending into the hold window")
    return Case(path, n, method, target, ramp, integrated, history, mid[0])


def translated_faces(n, shift):
    """Move the physical bounds, keeping each face's original label."""
    def lattice(value, dim):
        # Match the clipper's treatment of coordinates on a grid plane,
        # even when 1/n cannot be represented exactly.
        q = (value + shift[dim]) / (1/n)
        nearest = round(q)
        return nearest if abs(q-nearest) <= 16*math.ulp(1.)*max(1., abs(q)) else q

    # Each face needs a fluid cell on the outside, including after snapping.
    if (not isinstance(shift, (tuple, list)) or len(shift) != 3 or
            any(type(delta) not in (int, float) or not -1 < delta < 1 for delta in shift) or
            any(not (0 < lattice(lo, d) and lattice(hi, d) < n)
                for d, (lo, hi) in enumerate((FULL, FULL, DEPTH)))):
        raise ValueError("Expected three finite shifts in metres keeping the bracket inside the unit cube")

    faces = {}
    for (axis, sign, plane), (name, rectangles) in FACES.items():
        u, v = (d for d in range(3) if d != axis)
        bounds = [(lattice(a, u), lattice(b, u), lattice(c, v), lattice(d, v))
                  for (a, b), (c, d) in rectangles]
        faces.setdefault((axis, sign), []).append((lattice(plane, axis), name, bounds))
    return faces


def classify(n, cell, xyz, vector, coverage, where, faces):
    axes = [i for i, value in enumerate(vector) if value]
    if len(axes) != 1 or not 0 <= cell < n**3:
        raise ValueError(f"Invalid axis-aligned area or cell in {where}")
    axis = axes[0]
    sign = 1 if vector[axis] > 0 else -1
    point = tuple(x*n for x in xyz)
    tolerance = 64 * math.ulp(1.) * n
    face = next((f for f in faces[axis, sign] if abs(f[0]-point[axis]) <= tolerance), None)
    if face is None:
        raise ValueError(f"Unexpected bracket face in {where}")
    level, name, rectangles = face
    # X-fast fluid cell. On a grid plane the positive normal uses the
    # higher cell, the negative normal the lower cell.
    ijk = (cell % n, cell // n % n, cell // (n*n))
    normal_cell = math.floor(level) if sign > 0 else math.ceil(level)-1
    if ijk[axis] != normal_cell or any(abs(x-i-.5) > .500000001 for x, i in zip(point, ijk)):
        raise ValueError(f"Patch and uniform grid cell disagree in {where}")
    u, v = [d for d in range(3) if d != axis]
    if not any(a-tolerance <= point[u] <= b+tolerance and c-tolerance <= point[v] <= d+tolerance
               for a, b, c, d in rectangles):
        raise ValueError(f"Centroid outside the bracket face in {where}")

    def width(dim, lo, hi):
        return max(0., min(hi, ijk[dim]+1) - max(lo, ijk[dim]))

    area = abs(vector[axis])
    if (name, cell) not in coverage:
        expected = math.fsum(width(u, a, b)*width(v, c, d) for a, b, c, d in rectangles) / n**2
        coverage[name, cell] = [0., expected]
    coverage[name, cell][0] += area
    return name, axis, area


def check_coverage(coverage, path):
    measured = {name: [] for name in AREAS}
    for (name, cell), (area, expected) in coverage.items():
        if not math.isclose(area, expected, rel_tol=1e-8):
            raise ValueError(f"{path} has invalid area on {name} in cell {cell}")
        measured[name].append(area)
    for name, expected in AREAS.items():
        if not math.isclose(math.fsum(measured[name]), expected, rel_tol=1e-10):
            raise ValueError(f"{path} has incomplete bracket coverage on {name}")


def step_loads(case, step, rows, geometry, faces):
    """Hold at most one interval of terms for accurate signed summation."""
    h = case.history
    coverage = {}
    cell_pressures = {}
    terms = {name: ([], [], [], []) for name in AREAS}
    count = 0
    for index, row in enumerate(rows):
        where = f"{case.path} at step {step}, patch {index}"
        if len(row) != len(HEADER) or row[3] != str(index) or index >= 500_000:
            raise ValueError(f"Invalid patch row or sequence in {where}")
        if (float(row[1]), float(row[2])) != (h["time"][step-1], h["dt"][step-1]):
            raise ValueError(f"Patch clock disagrees with history in {where}")
        cell = int(row[4])
        shape = tuple(map(float, row[5:11]))
        if step == 1:
            if not all(map(math.isfinite, shape)):
                raise ValueError(f"Nonfinite geometry in {where}")
            face, axis, area = classify(case.edge, cell, shape[:3], shape[3:], coverage, where, faces)
            geometry.append((cell, shape, face, axis, area))
        else:
            if index >= len(geometry) or (cell, shape) != geometry[index][:2]:
                raise ValueError(f"Patch geometry changed in {where}")
            face, axis, area = geometry[index][2:]
        p, centre, *shear = map(float, row[11:])
        if not all(map(math.isfinite, (p, centre, *shear))) or shear[axis] != 0:
            raise ValueError(f"Invalid pressure or tangential shear in {where}")
        if cell_pressures.setdefault(cell, centre) != centre:
            raise ValueError(f"Inconsistent cell pressure in {where}")
        ax = shape[3]
        cell_load, correction, pressure, viscous = terms[face]
        cell_load.append(-centre * ax)
        correction.append(-(p-centre) * ax)
        pressure.append(-p * ax)
        viscous.append(shear[0] * area)
        count += 1
    if step == 1:
        check_coverage(coverage, case.path)
    if count != len(geometry):
        raise ValueError(f"{case.path} has incomplete patches at step {step}")
    loads = {name: tuple(map(math.fsum, values)) for name, values in terms.items()}
    for column, component in ((2, "pressure"), (3, "viscous")):
        total = math.fsum(v[column] for v in loads.values())
        magnitude = math.fsum(abs(x) for columns in terms.values() for x in columns[column])
        if abs(total-h[component][step-1]) > 1e-11*magnitude:
            raise ValueError(f"{case.path} {component} force disagrees with history at step {step}")
    return loads


def read_loads(case, *, shift=(0., 0., 0.), geometry=None):
    """Stream face totals for the bracket translated by XYZ metres.

    Optionally pass an empty list to receive (cell, shape, face, axis, area)
    tuples in patch order. Shape contains the world centroid and area vector.
    The face names refer to the unshifted bracket.
    """
    if geometry is not None and (not isinstance(geometry, list) or geometry):
        raise ValueError("Expected an empty geometry list")
    faces = translated_faces(case.edge, shift)
    patches, steps = [], []
    with case.path.open(encoding="utf-8", newline="") as stream:
        reader = csv.reader(stream, strict=True)
        if tuple(next(reader, ())) != HEADER:
            raise ValueError(f"{case.path} needs an interval patch header")
        for i, (step, rows) in enumerate(groupby(reader, key=lambda r: r[0] if r else ""), 1):
            if step != str(i) or i > len(case.history["dt"]):
                raise ValueError(f"{case.path} has an invalid step sequence")
            steps.append(step_loads(case, i, rows, patches, faces))
    if len(steps) != len(case.history["dt"]):
        raise ValueError(f"{case.path} does not cover the accepted history")
    if geometry is not None:
        geometry.extend(patches)
    return steps


def means(steps, dt, indices):
    duration = math.fsum(dt[i] for i in indices)
    result = {}
    for name in AREAS:
        components = [math.fsum(steps[i][name][j]*dt[i] for i in indices)/duration
                      for j in range(4)]
        result[name] = [*components, math.fsum(components[2:])]
    result["Total"] = list(map(math.fsum, zip(*result.values())))
    return result


def compare(a, b):
    if a.edge == b.edge:
        raise ValueError("Use two different grid resolutions")
    if (a.method, a.target, a.ramp, a.integrated) != (b.method, b.target, b.ramp, b.integrated):
        raise ValueError("Use matching wall methods, target speeds and startup treatments")
    h = a.history
    if a.split != b.split or any(h[k] != b.history[k] for k in ("time", "dt")):
        raise ValueError("Use identical accepted time and step schedules")
    one, two = read_loads(a), read_loads(b)
    for label, indices in (("startup", range(a.split)), ("hold", range(a.split, len(one)))):
        before, after = (means(steps, h["dt"], indices) for steps in (one, two))
        for name in before:
            row = dict(first_edge=a.edge, second_edge=b.edge, wall=a.method,
                       target_m_s=a.target, ramp_s=a.ramp, integrated=int(a.integrated),
                       window=label, start_s=h["time"][a.split-1] if indices.start else 0.,
                       end_s=h["time"][indices.stop-1], steps=len(indices), face=name,
                       area_m2=AREAS.get(name, math.fsum(AREAS.values())))
            for key, x, y in zip(COMPONENTS, before[name], after[name]):
                row[f"first_{key}_x_n"] = x
                row[f"second_{key}_x_n"] = y
                row[f"delta_{key}_x_n"] = y - x
            if not all(math.isfinite(v) for v in row.values() if isinstance(v, float)):
                raise ValueError("Mean force outside representable range")
            yield row


def study(specs, split, as_csv=False, html=None):
    if len(specs) != 2 or not math.isfinite(split) or split <= 0:
        raise ValueError("Supply two grids and a finite positive split time")
    if as_csv and html is not None:
        raise ValueError("Select only one report format")
    a, b = (read_case(spec, split) for spec in specs)
    rows = list(compare(a, b))
    if html is not None:
        template = Path(__file__).with_name("bracket_patches.html").read_text(encoding="utf-8")
        if template.count("__PATCH_DATA__") != 1:
            raise ValueError("Expected one patch data placeholder in the HTML template")
        data = json.dumps(rows, allow_nan=False, separators=(",", ":"))
        data = data.replace("<", "\\u003c").replace(">", "\\u003e").replace("&", "\\u0026")
        with Path(html).open("x", encoding="utf-8") as output:
            output.write(template.replace("__PATCH_DATA__", data))
        return f"Wrote {a.edge}³ → {b.edge}³ patch comparison to {html}"
    if as_csv:
        output = io.StringIO()
        writer = csv.DictWriter(output, fieldnames=list(rows[0]), lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)
        return output.getvalue().rstrip("\n")
    startup = "projected start" if not a.ramp else (
        f"{a.ramp*1000:g} ms ramp with " + ("interval means" if a.integrated else "step starts"))
    lines = [
        f"### Bracket drag · {a.edge}³ → {b.edge}³ · {a.method} · {a.target:g} m/s · {startup}",
        "Time-weighted mean +X forces in mN. Changes are second grid minus first. "
        "Face labels give the outward normal and coordinate in metres.",
        "Pressure change equals the cell contribution plus the reconstruction correction. "
        "Drag change equals pressure change plus viscous change.",
    ]
    for row in rows:
        if row["face"] == next(iter(AREAS)):
            lines.extend(["", f"#### {row['window'].title()} · {1000*row['start_s']:g}–"
                          f"{1000*row['end_s']:g} ms · {row['steps']} steps", "",
                          f"| Face | Area (m²) | Drag {a.edge}³ | Drag {b.edge}³ | Δ cell "
                          "| Δ reconstruction | Δ pressure | Δ viscous | Δ drag |",
                          "|---|---:|---:|---:|---:|---:|---:|---:|---:|"])
        forces = [row["first_drag_x_n"], row["second_drag_x_n"],
                  *(row[f"delta_{key}_x_n"] for key in COMPONENTS)]
        lines.append(f"| {row['face']} | {row['area_m2']:.6g} | "
                     + " | ".join(f"{1000*x:.7g}" for x in forces) + " |")
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--split-s", type=float, required=True, help="accepted startup end in seconds")
    output = parser.add_mutually_exclusive_group()
    output.add_argument("--csv", action="store_true", help="emit per-face SI results")
    output.add_argument("--html", type=Path, metavar="PATH", help="create a new offline report")
    parser.add_argument("runs", nargs=2, metavar="EDGE=NAME.patches.csv")
    args = parser.parse_args()
    try:
        print(study(args.runs, args.split_s, args.csv, args.html))
    except (OSError, KeyError, TypeError, ValueError, csv.Error, OverflowError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
