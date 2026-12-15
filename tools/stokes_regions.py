"""Audit embedded shear by physical face and edge region.

    python3 -B tools/stokes_regions.py RUN.csv [MORE.csv ...] > summary.csv

Each file contains one 8 ms bracket cycle. The operator error is the
wall stress error on the exact face velocities, scaled by the endpoint
sine. The input error is the remaining change on the computed velocities.
Their sum is the endpoint error. Applied stresses use the start sine.

All percentages use the space-time RMS of the prescribed centroid
stresses. The signed cross term includes the factor of two, so
error_pct² = operator_pct² + input_pct² + cross_pct2. The force error
uses an independent continuous surface integral. Regional sums verify
the reported reaction but cannot recover individual patch locations.
"""

import argparse
import csv
from itertools import groupby
import math
from pathlib import Path
import sys


RUN = ("backend", "n", "shift_cells", "steps", "method")
FACES = ("x-high", "x-low", "x-notch", "y-high", "y-low", "y-notch", "z-high", "z-low")
GROUPS = tuple((face, region) for face in FACES for region in ("edge", "flat"))
SQUARES = (
    "unit_pa2_m2",
    "operator_pa2_m2",
    "input_pa2_m2",
    "cross_pa2_m2",
    "error_pa2_m2",
    "peak_pa",
    "applied_pa2_m2",
)
VECTORS = {
    name: tuple(f"{name}_{axis}_n" for axis in "xyz")
    for name in ("unit", "operator", "endpoint", "applied", "analytic", "reaction")
}
HEADER = (
    *RUN,
    "step",
    "face",
    "region",
    "patches",
    "area_m2",
    "stencil_m2",
    *SQUARES,
    *(k for keys in VECTORS.values() for k in keys),
)
SUMMARY = (
    *RUN,
    "area_m2",
    "stencil_m2",
    "unit_rms_pa",
    "operator_pct",
    "input_pct",
    "cross_pct2",
    "error_pct",
    "applied_pct",
    "peak_pa",
    "applied_force_rms_n",
    "reaction_defect_n",
)
FORCE_TOL = 1e-15


def amplitude(i, steps):
    return 0.0 if (2 * i) % steps == 0 else math.sin(math.tau * i / steps)


def geometry(n, shift_cells):
    """Areas and unit-amplitude shear integral on eight physical faces.

    On a wall with outward normal m, the curl field gives traction
    μ (m × D) times the second normal derivative of the stream function.
    The normal factor has a double root. The two tangent polynomials
    have degree at most ten, so six Gauss nodes per interval suffice.
    """
    offset = shift_cells / n
    x = (0.21 + offset, 0.42 + offset, 0.79 + offset)
    y = (0.21, 0.42, 0.79)
    z = (0.28, 0.72)

    def integral(roots, bounds):
        lo, hi = bounds
        half = (hi - lo) / 2
        total = 0.0
        for t, w in (
            (0.2386191860831969, 0.467913934572691),
            (0.6612093864662645, 0.3607615730481386),
            (0.932469514203152, 0.1713244923791704),
        ):
            for s in (-t, t):
                p = lo + half * (1 + s)
                total += w * math.prod((p - r) ** 2 for r in (0, *roots, 1))
        return half * total

    # Side rectangles and two disjoint rectangles making up each L cap.
    area = {}
    hessian = [0.0, 0.0, 0.0]
    for d, (roots, u, v) in enumerate(((x, y, z), (y, x, z), (z, x, y))):
        for i, p in enumerate(roots):
            label = ("low", "high") if d == 2 else ("low", "notch", "high")
            if d == 2:
                rectangles = ((u[::2], v[:2]), (u[:2], v[1:]))
            else:
                rectangles = (((u[::2], u[1:], u[:2])[i], v),)
            area["xyz"[d] + "-" + label[i]] = math.fsum(
                (b - a) * (f - e) for (a, b), (e, f) in rectangles
            )
            normal = 2 * math.prod((p - r) ** 2 for r in (0, *roots, 1) if r != p)
            surface = math.fsum(integral(u, a) * integral(v, b) for a, b in rectangles)
            hessian[d] += (-1 if i == 0 else 1) * normal * surface
    a, b, c = hessian
    return area, tuple(
        0.002 * 3e10 * w for w in (b + 0.6 * c, 0.8 * c - a, -0.6 * a - 0.8 * b)
    )


def parse(cells):
    if len(cells) != len(HEADER):
        raise ValueError("Expected a complete shear region")
    row = dict(zip(HEADER, cells, strict=True))
    if row["backend"] not in ("cpu-mg", "cuda-mg"):
        raise ValueError("Unknown pressure backend")
    if row["method"] not in ("donor", "centered", "planar", "average"):
        raise ValueError("Unknown embedded wall method")
    for name in ("n", "steps", "step", "patches"):
        if not row[name].isascii() or not row[name].isdigit():
            raise ValueError(f"Malformed {name}")
        row[name] = int(row[name])
    for name in ("shift_cells", *HEADER[9:]):
        value = row[name]
        try:
            if not value.isascii() or "_" in value or value.strip() != value:
                raise ValueError
            row[name] = float(value)
        except ValueError:
            raise ValueError(f"Malformed {name}") from None
        if not math.isfinite(row[name]):
            raise ValueError(f"Nonfinite {name}")
    if not 32 <= row["n"] <= 164 or abs(row["shift_cells"]) > 0.5:
        raise ValueError("Invalid grid edge or X shift")
    if not 4 <= row["steps"] <= 4096:
        raise ValueError("Invalid cycle length")
    if not 0 < row["patches"] < 2**64:
        raise ValueError("Invalid patch count")
    return row


def force(row, name):
    return tuple(row[k] for k in VECTORS[name])


def difference(x, scale, y):
    return tuple(v - scale * w for v, w in zip(x, y, strict=True))


def check_region(row):
    area, stencil = row["area_m2"], row["stencil_m2"]
    if not 0 < area <= row["patches"] / row["n"] ** 2 * (1 + 1e-10):
        raise ValueError("Invalid area for patch count")
    if not 0 <= stencil <= area or (stencil and row["method"] in ("donor", "centered")):
        raise ValueError("Invalid stencil area")
    unit, operator, inputs, cross, error, peak, applied = (row[k] for k in SQUARES)
    if unit <= 0 or min(operator, inputs, error, peak, applied) < 0:
        raise ValueError("Invalid integrated square or peak")
    a = amplitude(row["step"], row["steps"])
    start = amplitude(row["step"] - 1, row["steps"])
    product = abs(a) * math.sqrt(operator) * math.sqrt(inputs)
    if abs(cross) > product * (1 + 1e-10):
        raise ValueError("Cross term exceeds the Cauchy bound")
    total = a * a * operator + inputs
    if (
        not math.isfinite(total)
        or abs(math.fsum((error, -total, -2 * cross))) > 1e-10 * total
    ):
        raise ValueError("Operator and input squares do not give endpoint error")
    if math.sqrt(error) > math.sqrt(area) * peak * (1 + 1e-10) or (
        error == 0 and peak != 0
    ):
        raise ValueError("Inconsistent peak shear error")

    t, s, e, p = (force(row, k) for k in ("unit", "operator", "endpoint", "applied"))
    normal = "xyz".index(row["face"][0])
    if any(v[normal] for v in (t, s, e, p)):
        raise ValueError("Non-tangential shear force")
    # Exact traction points along the outward normal crossed with D.
    sign = -1 if row["face"].endswith("low") else 1
    oriented = sign * (-t[1], t[0], t[1])[normal]
    if abs(0.8 * t[0] - 0.6 * t[1] + t[2]) > FORCE_TOL or oriented <= 0:
        raise ValueError("Wrong unit shear direction")
    if row["step"] == 1 and (any(p) or applied or any(force(row, "reaction"))):
        raise ValueError("Applied stress must start from rest")
    # Each regional force is the integral of the corresponding field.
    # Cauchy gives |sum A v|² <= (sum A) (sum A |v|²).
    op_force = difference(s, 1, t)
    input_force = difference(e, a, s)
    for name, v, square in (
        ("unit", t, unit),
        ("operator", op_force, operator),
        ("input", input_force, inputs),
        ("endpoint", difference(e, a, t), error),
        ("applied", difference(p, start, t), applied),
    ):
        if math.hypot(*v) > math.sqrt(area * square) + FORCE_TOL:
            raise ValueError(f"Inconsistent {name} force and integrated square")

    # Repeat Cauchy after removing the two mean vectors. This checks
    # the sign of the cross term when the mean stresses dominate.
    def scatter(v, square):
        floor = max(0, math.hypot(*v) - FORCE_TOL)
        return math.sqrt(max(0, area * square - floor * floor))

    dot = math.fsum(x * y for x, y in zip(op_force, input_force, strict=True))
    bound = abs(a) * scatter(op_force, operator) * scatter(input_force, inputs)
    slack = FORCE_TOL * (
        math.sqrt(area * operator) + math.sqrt(area * inputs) + FORCE_TOL
    )
    if abs(area * cross - a * dot) > bound + slack:
        raise ValueError("Cross term disagrees with the signed regional forces")


def reaction_defect(group):
    applied = [math.fsum(row[k] for row in group) for k in VECTORS["applied"]]
    return math.dist(applied, force(group[0], "reaction"))


def read_run(reader):
    if tuple(next(reader, ())) != HEADER:
        raise ValueError("Invalid shear region header")
    rows = []
    for cells in reader:
        row = parse(cells)
        key = tuple(row[k] for k in RUN)
        if not rows:
            run = key
            areas, analytic = geometry(row["n"], row["shift_cells"])
        elif key != run:
            raise ValueError("Changed backend, grid, shift, steps or method")
        k, group = divmod(len(rows), len(GROUPS))
        if (
            k >= row["steps"]
            or k + 1 != row["step"]
            or GROUPS[group] != (row["face"], row["region"])
        ):
            raise ValueError("Missing, repeated or out-of-order region")
        check_region(row)
        if k:
            for name in (
                "patches",
                "area_m2",
                "stencil_m2",
                "unit_pa2_m2",
                "operator_pa2_m2",
                *VECTORS["unit"],
                *VECTORS["operator"],
            ):
                if row[name] != rows[group][name]:
                    raise ValueError(f"Changed fixed {name}")
        if math.dist(force(row, "analytic"), analytic) > FORCE_TOL or (
            rows and force(row, "analytic") != force(rows[0], "analytic")
        ):
            raise ValueError("Wrong analytical shear integral")
        if group and force(row, "reaction") != force(rows[-1], "reaction"):
            raise ValueError("Changed reaction within interval")
        if group % 2 and not math.isclose(
            rows[-1]["area_m2"] + row["area_m2"], areas[row["face"]], rel_tol=1e-11
        ):
            raise ValueError("Edge and flat areas do not cover face")
        rows.append(row)
        if (
            group == len(GROUPS) - 1
            and reaction_defect(rows[-len(GROUPS) :]) > FORCE_TOL
        ):
            raise ValueError("Applied forces do not give wall reaction")
    if not rows or len(rows) != len(GROUPS) * rows[0]["steps"]:
        raise ValueError("Incomplete shear region cycle")
    return run, rows


def audit(paths):
    """Validate full cycles in input order without assuming convergence."""
    results, seen = [], set()
    for path in paths:
        with Path(path).open(encoding="utf-8", newline="") as stream:
            reader = csv.reader(stream, strict=True)
            try:
                run, rows = read_run(reader)
                if run in seen:
                    raise ValueError("Duplicate shear region run")
                seen.add(run)
                results.extend(rows)
            except (ArithmeticError, ValueError, csv.Error) as error:
                raise ValueError(f"{path} line {reader.line_num} — {error}") from error
    if not results:
        raise ValueError("Expected at least one shear region run")
    return results


def summaries(rows):
    """Reduce verified rows to one result per run."""
    results = []
    for key, cycle in groupby(rows, lambda r: tuple(r[k] for k in RUN)):
        history = list(cycle)
        first = history[: len(GROUPS)]
        steps = first[0]["steps"]
        area = math.fsum(r["area_m2"] for r in first)
        unit = math.fsum(r["unit_pa2_m2"] for r in first)
        # For equally spaced samples of one period, sum sin² = steps/2.
        denominator = unit * steps / 2
        forces, defects = [], []
        for k in range(steps):
            group = history[k * len(GROUPS) : (k + 1) * len(GROUPS)]
            reaction = force(group[0], "reaction")
            analytic = force(group[0], "analytic")
            forces.append(
                math.hypot(*difference(reaction, amplitude(k, steps), analytic))
            )
            defects.append(reaction_defect(group))
        result = dict(zip(RUN, key, strict=True))
        result.update(
            area_m2=area,
            stencil_m2=math.fsum(r["stencil_m2"] for r in first),
            unit_rms_pa=math.sqrt(unit / area),
            operator_pct=100
            * math.sqrt(math.fsum(r["operator_pa2_m2"] for r in first) / unit),
            cross_pct2=20000
            * math.fsum(r["cross_pa2_m2"] for r in history)
            / denominator,
            peak_pa=max(r["peak_pa"] for r in history),
            applied_force_rms_n=math.hypot(*forces) / math.sqrt(steps),
            reaction_defect_n=max(defects),
        )
        for field in ("input", "error", "applied"):
            squares = math.fsum(r[f"{field}_pa2_m2"] for r in history)
            result[f"{field}_pct"] = 100 * math.sqrt(squares / denominator)
        if not all(math.isfinite(result[k]) for k in SUMMARY[len(RUN) :]):
            raise ValueError("Nonfinite shear region summary")
        results.append({k: result[k] for k in SUMMARY})
    return results


def main():
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("inputs", type=Path, nargs="+")
    args = parser.parse_args()
    try:
        rows = summaries(audit(args.inputs))
    except (ArithmeticError, OSError, ValueError) as error:
        parser.error(str(error))
    writer = csv.DictWriter(sys.stdout, SUMMARY, lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)


if __name__ == "__main__":
    main()
