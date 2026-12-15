"""Audit sealed-bracket pressure work and summarize the axis measurements.

    python3 tools/pressure_work.py RUN.csv [MORE.csv ...] > summary.csv

Supply one complete voxel_pressure_work CSV per backend, grid edge and X
shift in cells. Each must have XYZ rows for hydro/standard, hydro/adjoint,
flow/standard, flow/adjoint and matched/adjoint, in that order. All inputs
are checked before any output. The five summary rows per file retain input
order and the solver's pressure and speed errors. Powers in W and energies
in J are signed axis sums. Absolute defect power sums the reported absolute
contributions. Force errors in N are Euclidean distances to the integral
of the prescribed pressure gradient over the translated solid.

The fixture is a sealed 1 m cube with density 2 kg/m³ and a 0.01 s step.
Standard and matched projections have an analytic pressure target. For
the other adjoint cases, the measured pressure and load errors are study
results. The same volume, force, power and energy identities still apply.
"""

import argparse
import csv
import math
from pathlib import Path
import sys


RUN = ("backend", "n", "shift_cells")
SETTINGS = (*RUN, "case", "metric")
SOLVER = ("iterations", "divergence_s_inv", "pressure_rms_pa", "speed_rms_m_s", "speed_max_m_s")
HEADER = (
    *SETTINGS, "axis", *SOLVER, "free_volume_m3", "blocked_volume_m3", "constrained_volume_m3",
    "flux_volume_m3", "free_force_n", "free_power_w", "divergence_power_w", "boundary_power_w",
    "defect_power_w", "abs_defect_power_w", "end_force_n", "cell_force_n", "linear_force_n",
    "applied_force_n", "exact_force_n", "kinetic_change_j", "correction_j",
)
TOTALS = ("free_power_w", "defect_power_w", "abs_defect_power_w", "kinetic_change_j", "correction_j")
FORCES = ("applied", "linear", "cell")
SUMMARY = (*SETTINGS, *SOLVER, *TOTALS, *(f"{m}_error_l2_n" for m in FORCES))
GROUPS = (("hydro", "standard"), ("hydro", "adjoint"), ("flow", "standard"),
          ("flow", "adjoint"), ("matched", "adjoint"))
GRADIENT = (1.1, -.43, .61)
SOLID_M3 = .21*.44*(.58+.37)
DT_S = .01
POWER_TOL_W = 1e-10
FORCE_TOL_N = 1e-8


def parse(cells, case, metric, axis):
    if len(cells) != len(HEADER):
        raise ValueError(f"Expected a complete {case}/{metric} {axis} row")
    row = dict(zip(HEADER, cells))
    if (row["case"], row["metric"], row["axis"]) != (case, metric, axis):
        raise ValueError(f"Expected {case}/{metric} axis {axis}")
    for key in ("n", "iterations"):
        if not row[key].isascii() or not row[key].isdigit():
            raise ValueError(f"Expected a nonnegative integer for {key}")
        row[key] = int(row[key])
    for key in ("shift_cells", *HEADER[7:]):
        value = row[key]
        if not value.isascii() or value.strip() != value or "_" in value:
            raise ValueError(f"Malformed {key}")
        row[key] = float(value)
        if not math.isfinite(row[key]):
            raise ValueError(f"Nonfinite {key}")
    if row["backend"] not in ("cpu-mg", "cuda-mg"):
        raise ValueError("Unexpected pressure backend")
    if not 16 <= row["n"] <= 256 or not -1 <= row["shift_cells"] <= 1:
        raise ValueError("Invalid grid edge or X shift")
    if not 0 <= row["divergence_s_inv"] <= 1e-7:
        raise ValueError("Divergence outside the accepted range")
    if row["pressure_rms_pa"] < 0 or not 0 <= row["speed_rms_m_s"] <= row["speed_max_m_s"]:
        raise ValueError("Invalid pressure or speed error")
    return row


def check_axis(r, gradient):
    def balance(name, tolerance, *parts):
        if abs(math.fsum(parts)) > tolerance:
            raise ValueError(f"Inconsistent {name}")

    blocked = r["blocked_volume_m3"]
    free = r["free_volume_m3"]
    constrained = r["constrained_volume_m3"]
    if min(free, r["flux_volume_m3"]) <= 0 or blocked < 0:
        raise ValueError("Invalid free, flux or blocked volume")
    balance("constrained volume", 1e-11, constrained, -1/r["n"])
    balance("fluid volume", 1e-11, free, blocked, constrained, SOLID_M3, -1.)

    exact = -gradient*SOLID_M3
    applied = r["applied_force_n"]
    balance("exact force", FORCE_TOL_N, r["exact_force_n"], -exact)
    balance("force reaction", FORCE_TOL_N, applied, -r["end_force_n"], r["free_force_n"])
    if r["metric"] == "standard" or r["case"] == "matched":
        if r["pressure_rms_pa"] > 1e-8:
            raise ValueError("Failed analytic pressure recovery")
        if r["speed_max_m_s"] > 1e-8:
            raise ValueError("Failed analytic velocity recovery")
        balance("linear force", FORCE_TOL_N, r["linear_force_n"], -exact)
    if r["metric"] == "standard":
        balance("blocked volume force", FORCE_TOL_N, applied, -exact, gradient*blocked)
    else:
        balance("adjoint cell force", FORCE_TOL_N, applied, -r["cell_force_n"])
    if r["metric"] == "standard" or r["case"] == "matched":
        # On an affine field the end cells span 1−h and each free
        # pressure jump is h times the gradient. The cell load couples
        # to aperture area even when the projection uses inertial mass.
        balance("end force", FORCE_TOL_N, r["end_force_n"], gradient*(1-1/r["n"]))
        balance("flux volume force", FORCE_TOL_N, r["cell_force_n"], -r["end_force_n"],
                -gradient*r["flux_volume_m3"])

    power, defect, absolute = r["free_power_w"], r["defect_power_w"], r["abs_defect_power_w"]
    boundary = r["boundary_power_w"]
    balance("sealed boundary power", POWER_TOL_W, boundary)
    balance("pressure work", POWER_TOL_W, power, -r["divergence_power_w"], -boundary, -defect)
    if absolute < 0 or absolute + POWER_TOL_W < abs(defect):
        raise ValueError("Invalid absolute defect power")
    if r["metric"] == "adjoint":
        balance("adjoint defect", POWER_TOL_W, defect)
        balance("adjoint absolute defect", POWER_TOL_W, absolute)
    if r["correction_j"] < 0:
        raise ValueError("Negative energy correction")
    balance("kinetic energy", 1e-11, r["kinetic_change_j"], r["correction_j"], -DT_S*power)


def summarize(rows):
    result = {k: rows[0][k] for k in (*SETTINGS, *SOLVER)}
    for key in TOTALS:
        result[key] = math.fsum(r[key] for r in rows)
    for method in FORCES:
        errors = (r[method+"_force_n"] + g*SOLID_M3 for r, g in zip(rows, GRADIENT, strict=True))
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
                    raise ValueError("Expected the pressure work CSV header")
                run = None
                volumes = {}
                for case, metric in GROUPS:
                    rows = []
                    for axis, g in zip("xyz", GRADIENT, strict=True):
                        row = parse(next(reader, ()), case, metric, axis)
                        identity = tuple(row[k] for k in RUN)
                        if run is None:
                            run = identity
                            if run in seen:
                                raise ValueError(f"Duplicate run {run}")
                            seen.add(run)
                        elif identity != run:
                            raise ValueError("Changed backend, grid edge or X shift")
                        if rows and any(row[k] != rows[0][k] for k in SOLVER):
                            raise ValueError("Solver metrics differ between axes")
                        check_axis(row, g)
                        geometry = tuple(row[k] for k in HEADER if k.endswith("_volume_m3"))
                        if volumes.setdefault(axis, geometry) != geometry:
                            raise ValueError("Geometry changed between projections")
                        rows.append(row)
                    summaries.append(summarize(rows))
                if next(reader, None) is not None:
                    raise ValueError("Unexpected trailing pressure work row")
            except (ValueError, ArithmeticError, csv.Error) as error:
                raise ValueError(f"{path} line {reader.line_num} — {error}") from error
    if not summaries:
        raise ValueError("Expected at least one pressure work run")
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
