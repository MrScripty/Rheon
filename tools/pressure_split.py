"""Audit sealed-bracket projections from voxel_pressure_work --gravity-split.

    python3 tools/pressure_split.py RUN.csv [MORE.csv ...] > summary.csv

Each file contains one backend, grid and X shift. The five XYZ groups must
be hydro, flow, dynamic, loaded and matched in order. Pressure and velocity
errors in dynamic and loaded measure the discretization. Adding a known
head must preserve the reduced pressure and velocity even in those cases.
All files are checked before any summary is written. Each output row gives
signed sums over axes in W and J, the sum of absolute face defects in W,
and Euclidean force errors in N relative to the total pressure gradient.
"""

import argparse
import csv
import math
from pathlib import Path
import sys

from pressure_work import DT_S, FORCE_TOL_N, FORCES, GRADIENT, POWER_TOL_W, RUN, SOLID_M3, SOLVER


CASES = ("hydro", "flow", "dynamic", "loaded", "matched")
DYNAMIC = (.31, .22, -.16)
SETTINGS = (*RUN, "case")
SHIFT_ERRORS = ("head_shift_pressure_max_pa", "head_shift_speed_max_m_s")
HEADER = (
    *SETTINGS, "axis", *SOLVER, "head_gradient_pa_m", "dynamic_gradient_pa_m",
    "free_volume_m3", "blocked_volume_m3", "constrained_volume_m3", "flux_volume_m3",
    "free_force_n", "free_power_w", "divergence_power_w", "boundary_power_w",
    "defect_power_w", "abs_defect_power_w", "gravity_force_n", "gravity_power_w",
    "potential_flux_power_w", "dynamic_power_w", "reaction_correction_n", "end_force_n",
    "cell_force_n", "linear_force_n", "applied_force_n", "exact_force_n",
    "kinetic_change_j", "correction_j", *SHIFT_ERRORS,
)
TOTALS = ("free_power_w", "defect_power_w", "abs_defect_power_w", "gravity_power_w",
          "potential_flux_power_w", "dynamic_power_w", "kinetic_change_j", "correction_j")
SUMMARY = (*SETTINGS, *SOLVER, *TOTALS, *(f"{m}_error_l2_n" for m in FORCES), *SHIFT_ERRORS)


def geometry(n, shift):
    """Return blocked wet half volumes and summed aperture times spacing.

    Count intersected grid planes including coincident walls. Along a
    fully blocked column only the two extreme planes can abut wet cells.
    Coordinates in cells are rounded to remove binary noise at alignment.
    """
    x = tuple(round(k*n/100 + shift, 12) for k in (21, 42, 79))
    y = (21*n/100, 42*n/100, 79*n/100)
    z0, z1 = 28*n/100, 72*n/100

    def full(a, b):
        return math.floor(b) - math.ceil(a)

    def side(normal, tangent):
        a, b, c = normal
        u, v, w = tangent
        # The row straddling the elbow closes only on the shorter arm.
        # Its wet half at that end is weighted by the width beyond v.
        halves = (full(u, w)*(a + 1 - math.ceil(a))
                  + full(u, v)*(math.floor(c) + 1 - c)
                  + (math.floor(w) - v)*(math.floor(b) + 1 - b))
        blocked = full(z0, z1)*halves/(2*n**3)
        area = .44*(.21*(full(a, c)+1) + .37*(full(a, b)+1))
        return blocked, (n-1-area)/n

    # Fully covered cap squares are the union of the two arm footprints.
    nx, ny = full(x[0], x[2]), full(y[0], y[2])
    cap = nx*ny - (nx-full(x[0], x[1]))*(ny-full(y[0], y[1]))
    blocked = cap*(z0 + 1 - math.ceil(z0) + math.floor(z1) + 1 - z1)/(2*n**3)
    area = .21*.95*(full(z0, z1)+1)
    return side(x, y), side(y, x), (blocked, (n-1-area)/n)


def parse(cells, case, axis):
    if len(cells) != len(HEADER):
        raise ValueError(f"Expected a complete {case} {axis} row")
    row = dict(zip(HEADER, cells, strict=True))
    if row["case"] != case or row["axis"] != axis:
        raise ValueError(f"Expected {case} axis {axis}")
    if row["backend"] not in ("cpu-mg", "cuda-mg"):
        raise ValueError("Unexpected pressure backend")
    for key in ("n", "iterations"):
        if not row[key].isascii() or not row[key].isdigit():
            raise ValueError(f"Expected a nonnegative integer for {key}")
        row[key] = int(row[key])
    for key in ("shift_cells", *HEADER[6:]):
        value = row[key]
        if not value.isascii() or value.strip() != value or "_" in value:
            raise ValueError(f"Malformed {key}")
        try:
            row[key] = float(value)
        except ValueError as error:
            raise ValueError(f"Malformed {key}") from error
        if not math.isfinite(row[key]):
            raise ValueError(f"Nonfinite {key}")
    if not 16 <= row["n"] <= 256 or not -1 <= row["shift_cells"] <= 1:
        raise ValueError("Invalid grid edge or X shift")
    if row["iterations"] > 2000 or not 0 <= row["divergence_s_inv"] <= 1e-7:
        raise ValueError("Iteration count or divergence outside solver limits")
    if row["pressure_rms_pa"] < 0 or not 0 <= row["speed_rms_m_s"] <= row["speed_max_m_s"]:
        raise ValueError("Invalid pressure or speed error")
    for key in SHIFT_ERRORS:
        limit = 1e-8 if case == "loaded" else 0.
        if not 0 <= row[key] <= limit:
            raise ValueError(f"Invalid {key} in {case}")
    return row


def balance(name, tolerance, *parts):
    if abs(math.fsum(parts)) > tolerance:
        raise ValueError(f"Inconsistent {name}")


def check_work(r, head, dynamic):
    power = r["free_power_w"]
    body, flux = r["gravity_power_w"], r["potential_flux_power_w"]
    defect, absolute = r["defect_power_w"], r["abs_defect_power_w"]
    balance("sealed boundary power", POWER_TOL_W, r["boundary_power_w"])
    balance("pressure work", POWER_TOL_W, power, -r["divergence_power_w"],
            -r["boundary_power_w"], -defect)
    balance("potential flux", POWER_TOL_W, flux, -body, -defect)
    balance("dynamic power", POWER_TOL_W, r["dynamic_power_w"], -power, -body)
    if absolute < 0 or absolute + POWER_TOL_W < abs(defect):
        raise ValueError("Invalid absolute defect power")
    if head == 0:
        balance("zero-head gravity work", POWER_TOL_W, body)
        balance("zero-head absolute defect", POWER_TOL_W, absolute)
    if dynamic == 0:
        balance("head-only dynamic work", POWER_TOL_W, r["dynamic_power_w"])
    if r["case"] == "hydro":
        # The reported maximum component error bounds every face speed
        # at rest, even when opposite face contributions cancel.
        peak = r["speed_max_m_s"]
        if absolute > POWER_TOL_W + abs(head)*peak*(r["free_volume_m3"] + r["flux_volume_m3"]):
            raise ValueError("Excess defect at rest")
        balance("gravity work at rest", POWER_TOL_W + abs(r["gravity_force_n"])*peak, body)
    if r["correction_j"] < 0:
        raise ValueError("Negative energy correction")
    balance("kinetic energy", 1e-11, r["kinetic_change_j"], r["correction_j"], -DT_S*power)


def check_axis(r, d, volumes, reference):
    case = r["case"]
    dynamic = 0. if case in ("hydro", "flow") else DYNAMIC[d]
    head = 0. if case == "dynamic" else GRADIENT[d]-dynamic
    total = head + dynamic
    balance("head gradient", 1e-14, r["head_gradient_pa_m"], -head)
    balance("dynamic gradient", 1e-14, r["dynamic_gradient_pa_m"], -dynamic)
    blocked, flux = volumes
    free = 1. - SOLID_M3 - 1/r["n"] - blocked
    balance("constrained volume", 1e-11, r["constrained_volume_m3"], -1/r["n"])
    balance("blocked volume", 1e-11, r["blocked_volume_m3"], -blocked)
    balance("free volume", 1e-11, r["free_volume_m3"], -free)
    balance("flux volume", 1e-11, r["flux_volume_m3"], -flux)
    balance("gravity force", FORCE_TOL_N, r["gravity_force_n"], -free*head)
    correction = r["reaction_correction_n"]
    balance("reaction correction", FORCE_TOL_N, correction, -(free-flux)*head)
    applied, end = r["applied_force_n"], r["end_force_n"]
    balance("force reaction", FORCE_TOL_N, applied, -end, r["free_force_n"])
    balance("cell reaction", FORCE_TOL_N, applied, -r["cell_force_n"], -correction)
    balance("exact force", FORCE_TOL_N, r["exact_force_n"], total*SOLID_M3)
    if case in ("hydro", "flow", "matched"):
        if r["pressure_rms_pa"] > 1e-8 or r["speed_max_m_s"] > 1e-8:
            raise ValueError("Failed analytic pressure or velocity recovery")
        balance("linear force", FORCE_TOL_N, r["linear_force_n"], total*SOLID_M3)
        balance("end force", FORCE_TOL_N, end, total*(1-1/r["n"]))
        balance("flux volume force", FORCE_TOL_N, r["cell_force_n"], -end, -total*flux)
    if case == "loaded":
        balance("head reaction shift", FORCE_TOL_N, applied, -reference["applied_force_n"],
                head*(SOLID_M3+blocked))
        balance("linear force shift", FORCE_TOL_N, r["linear_force_n"], -reference["linear_force_n"],
                head*SOLID_M3)
        balance("end force shift", FORCE_TOL_N, end, -reference["end_force_n"], head*(1-1/r["n"]))
        # The difference in error norms cannot exceed the maximum change
        # after subtracting the known head and the pressure gauge.
        for key, bound in zip(("pressure_rms_pa", "speed_rms_m_s", "speed_max_m_s"),
                              (SHIFT_ERRORS[0], SHIFT_ERRORS[1], SHIFT_ERRORS[1]), strict=True):
            if abs(r[key]-reference[key]) > r[bound]+1e-12:
                raise ValueError(f"Inconsistent head shift in {key}")
    check_work(r, head, dynamic)


def summarize(rows):
    result = {k: rows[0][k] for k in (*SETTINGS, *SOLVER, *SHIFT_ERRORS)}
    for key in TOTALS:
        result[key] = math.fsum(r[key] for r in rows)
    gradient = DYNAMIC if result["case"] == "dynamic" else GRADIENT
    for method in FORCES:
        errors = (r[method+"_force_n"] + g*SOLID_M3 for r, g in zip(rows, gradient, strict=True))
        norm = math.hypot(*errors)
        if not math.isfinite(norm):
            raise ValueError(f"Nonfinite {method} force norm")
        result[method+"_error_l2_n"] = norm
    return result


def audit(paths):
    summaries, seen = [], set()
    for path in paths:
        with Path(path).open(encoding="utf-8", newline="") as stream:
            reader = csv.reader(stream, strict=True)
            try:
                if tuple(next(reader, ())) != HEADER:
                    raise ValueError("Expected the gravity-split CSV header")
                run = None
                reference = {}
                for case in CASES:
                    rows = []
                    for d, axis in enumerate("xyz"):
                        row = parse(next(reader, ()), case, axis)
                        identity = tuple(row[k] for k in RUN)
                        if run is None:
                            run = identity
                            if run in seen:
                                raise ValueError(f"Duplicate run {run}")
                            seen.add(run)
                            volumes = geometry(row["n"], row["shift_cells"])
                        elif run != identity:
                            raise ValueError("Changed backend, grid edge or X shift")
                        if rows and any(row[k] != rows[0][k] for k in (*SOLVER, *SHIFT_ERRORS)):
                            raise ValueError("Solver metrics differ between axes")
                        check_axis(row, d, volumes[d], reference.get(axis))
                        if case == "dynamic":
                            reference[axis] = row
                        rows.append(row)
                    summaries.append(summarize(rows))
                if next(reader, None) is not None:
                    raise ValueError("Unexpected trailing gravity-split row")
            except (ValueError, ArithmeticError, csv.Error) as error:
                raise ValueError(f"{path} line {reader.line_num} — {error}") from error
    if not summaries:
        raise ValueError("Expected at least one gravity-split run")
    return summaries


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("inputs", type=Path, nargs="+")
    args = parser.parse_args()
    try:
        rows = audit(args.inputs)
    except (OSError, ValueError) as error:
        parser.error(str(error))
    writer = csv.DictWriter(sys.stdout, SUMMARY, lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)


if __name__ == "__main__":
    main()
