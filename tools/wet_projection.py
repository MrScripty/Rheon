"""Check the sealed 3D bracket projections and summarize the load errors.

    python3 -B tools/wet_projection.py RUN.csv [MORE.csv ...] > summary.csv

Each voxel_wet_projection file covers one grid, X shift in voxels and
backend. Include hydro and flow for each method or supply a separate
ramp file for one-step acceleration from rest. Ramp uses the same
prescribed pressure as flow. Any nonempty set of methods is valid.
The output keeps input order and reports Euclidean errors in newtons for
the momentum reaction and three surface pressure reconstructions. The
signed pressure work minus flux work in joules can be nonzero for mac.
Every input is checked before any output is written.
"""

import argparse
import csv
import math
from pathlib import Path
import sys

from pressure_split import geometry
from pressure_work import DT_S, GRADIENT, RUN, SOLID_M3


CONTROLS = ("mac", "prism", "adjoint")
DIAGONAL = ("diagonal6", "distributed", "sqrt")
METHODS = (*CONTROLS, "spread6", "force6", "balanced6", *DIAGONAL)
CASES = ("hydro", "flow", "ramp")
KEY = (*RUN, "case", "method")
NORMS = (("pressure", "pa"), ("speed", "m_s"), ("stored", "m_s"), ("body", "m_s2"))
METRICS = (
    *(f"{name}_{which}_{unit}" for name, unit in NORMS for which in ("rms", "max")),
    "divergence_s_inv", "residual_m3_s2", "lower_bound", "upper_bound",
    "kinetic_j", "loss_j", "work_j", "flux_work_j", "target_divergence_s_inv",
)
FORCES = ("force", "cell", "linear", "quadratic")
AXIS_COLUMNS = (
    "volume_{}_m3", "impulse_{}_ns", "free_{}_n", "end_{}_n", "force_{}_n",
    "exact_{}_n", "cell_{}_n", "linear_{}_n", "quadratic_{}_n",
)
HEADER = (*KEY, "outer", "inner", *METRICS,
          *(column.format(axis) for axis in "xyz" for column in AXIS_COLUMNS))
SUMMARY = (*KEY, "outer", "inner", *METRICS, "work_defect_j",
           *(f"{name}_error_l2_n" for name in FORCES))


def exact_force(case, shift_m):
    """Subtract a 0.37 m square notch from a 0.58 m square extrusion.

    The integral of an affine pressure gradient over either prism equals
    its volume times the gradient at its centre. The pressure force on
    the bracket points opposite that gradient.
    """
    if case == "hydro":
        return tuple(-SOLID_M3 * g for g in GRADIENT)

    def gradient(y):
        x = y + shift_m
        return (1.1 + .7*x + .51*y - .28*.5,
                -.43 + .51*x - .5*y + .36*.5,
                .61 - .28*x + .36*y + .9*.5)

    return tuple(.44 * (.37**2 * notch - .58**2 * full)
                 for full, notch in zip(gradient(.5), gradient(.605), strict=True))


def parse(cells):
    if len(cells) != len(HEADER):
        raise ValueError("Expected a complete wet projection row")
    r = dict(zip(HEADER, cells, strict=True))
    if r["backend"] not in ("cpu-mg", "cuda-mg"):
        raise ValueError("Unsupported pressure backend")
    if r["method"] not in METHODS or r["case"] not in CASES:
        raise ValueError("Unsupported case or method")
    for key in ("n", "outer", "inner"):
        value = r[key]
        if not value.isascii() or not value.isdigit():
            raise ValueError(f"Expected an integer for {key}")
        r[key] = int(value)
    for key in ("shift_cells", *HEADER[7:]):
        value = r[key]
        if not value.isascii() or value.strip() != value or "_" in value:
            raise ValueError(f"Malformed {key}")
        try:
            r[key] = float(value)
        except ValueError as error:
            raise ValueError(f"Malformed {key}") from error
        if not math.isfinite(r[key]):
            raise ValueError(f"Nonfinite {key}")
    if not 32 <= r["n"] <= 164 or abs(r["shift_cells"]) > .5:
        raise ValueError("Invalid grid edge or X shift")
    if not 1 <= r["outer"] <= 60 or r["inner"] < 1:
        raise ValueError("Invalid iteration count")
    return r


def balance(name, tolerance, *terms):
    if abs(math.fsum(terms)) > tolerance:
        raise ValueError(f"Inconsistent {name}")


def check_solver(r):
    for name, unit in NORMS:
        if not 0 <= r[f"{name}_rms_{unit}"] <= r[f"{name}_max_{unit}"]:
            raise ValueError(f"Invalid {name} error norms")
    if not 0 < r["lower_bound"] <= 1 <= r["upper_bound"]:
        raise ValueError("Invalid pressure form bounds")
    if r["method"] in ("mac", "prism") and (r["lower_bound"], r["upper_bound"]) != (1., 1.):
        raise ValueError("Expected unit pressure form bounds")
    if r["method"] in (*CONTROLS, *DIAGONAL) and r["outer"] != 1:
        raise ValueError("Expected one outer iteration")
    if r["method"] in CONTROLS:
        if r["body_max_m_s2"] > 1e-13:
            raise ValueError("Unexpected control body error")
        for norm in ("max", "rms"):
            balance("control velocity", 1e-13, r[f"stored_{norm}_m_s"], -r[f"speed_{norm}_m_s"])
    if r["case"] == "hydro" and r["method"] != "adjoint":
        if r["pressure_max_pa"] > 1e-8 or max(r["speed_max_m_s"], r["stored_max_m_s"]) > 1e-8:
            raise ValueError("Hydrostatic recovery failed")
    div = r["divergence_s_inv"]
    if not 0 <= div <= 1e-7 or not 0 <= r["target_divergence_s_inv"] <= 1e-8:
        raise ValueError("Invalid divergence")
    if r["case"] == "hydro" and r["target_divergence_s_inv"] != 0:
        raise ValueError("Nonzero target divergence at rest")
    # The integrated residual is ||V div / dt||₂ and V is at most h³.
    limit = div / DT_S * math.sqrt((1 - SOLID_M3) / r["n"]**3)
    if not 0 <= r["residual_m3_s2"] <= min(1e-10, limit + 1e-15):
        raise ValueError("Invalid integrated residual")
    if r["loss_j"] < 0:
        raise ValueError("Negative projection loss")
    balance("kinetic energy", 1e-12, r["kinetic_j"], r["loss_j"], -r["work_j"])
    if r["method"] != "mac":
        balance("pressure work", 1e-12, r["work_j"], -r["flux_work_j"])
    # Subtract the pressure gauge before bounding the volume work. Both
    # prescribed pressures have magnitude below 5 Pa on the unit cube.
    limit = DT_S * div * (1 - SOLID_M3) * (5 + r["pressure_max_pa"])
    balance("flux work", limit + 1e-13, r["flux_work_j"])


def summarize(r):
    check_solver(r)
    n, shift = r["n"], r["shift_cells"]
    exact = exact_force(r["case"], shift / n)
    active = 1 - SOLID_M3 - 1/n
    rest_loss = 0.
    for axis, (blocked, prism), g, target in zip("xyz", geometry(n, shift), GRADIENT, exact, strict=True):
        volume = active
        if r["method"] in ("mac", "adjoint"):
            volume -= blocked
        elif r["method"] == "prism":
            volume = prism
        free, end = r[f"free_{axis}_n"], r[f"end_{axis}_n"]
        balance(f"{axis} volume", 1e-10, r[f"volume_{axis}_m3"], -volume)
        balance(f"{axis} exact force", 1e-12, r[f"exact_{axis}_n"], -target)
        balance(f"{axis} reaction", 1e-10, r[f"force_{axis}_n"], free, -end)
        balance(f"{axis} impulse", 1e-11, r[f"impulse_{axis}_ns"], -DT_S * free)
        if r["method"] in ("adjoint", "prism"):
            balance(f"{axis} cell reaction", 1e-9, r[f"cell_{axis}_n"], free, -end)
        if r["case"] == "hydro" and r["method"] != "adjoint":
            balance(f"{axis} end force", 1e-8, end, g * (1 - 1/n))
            balance(f"{axis} free force", 1e-8, free, g * volume)
            balance(f"{axis} linear force", 1e-8, r[f"linear_{axis}_n"], -target)
            balance(f"{axis} quadratic force", 1e-8, r[f"quadratic_{axis}_n"], -target)
            balance(f"{axis} cell force", 1e-8, r[f"cell_{axis}_n"], -end, -g * prism)
            # The whole predictor speed dt*g/rho is removed at rest, rho = 2 kg/m³.
            rest_loss += volume * (DT_S * g)**2 / 4
    if rest_loss:
        balance("hydrostatic projection loss", 1e-11, r["loss_j"], -rest_loss)

    result = {k: r[k] for k in (*KEY, "outer", "inner", *METRICS)}
    result["work_defect_j"] = r["work_j"] - r["flux_work_j"]
    for name in FORCES:
        norm = math.dist(exact, [r[f"{name}_{axis}_n"] for axis in "xyz"])
        if not math.isfinite(norm):
            raise ValueError(f"Nonfinite {name} force error")
        result[f"{name}_error_l2_n"] = norm
    return result


def audit(paths):
    summaries, seen = [], set()
    for path in paths:
        with Path(path).open(encoding="utf-8", newline="") as stream:
            reader = csv.reader(stream, strict=True)
            try:
                if tuple(next(reader, ())) != HEADER:
                    raise ValueError("Expected the wet projection CSV header")
                run = None
                methods = {case: set() for case in CASES}
                bounds = {}
                for cells in reader:
                    row = parse(cells)
                    identity = tuple(row[k] for k in RUN)
                    if run is None:
                        run = identity
                    elif run != identity:
                        raise ValueError("Changed backend, grid edge or X shift")
                    key = tuple(row[k] for k in KEY)
                    if key in seen:
                        raise ValueError(f"Duplicate projection {key}")
                    seen.add(key)
                    method = row["method"]
                    methods[row["case"]].add(method)
                    limits = row["lower_bound"], row["upper_bound"]
                    if bounds.setdefault(method, limits) != limits:
                        raise ValueError("Pressure form bounds changed between cases")
                    summaries.append(summarize(row))
                if methods["ramp"]:
                    if methods["hydro"] or methods["flow"]:
                        raise ValueError("Expected ramp in a separate file")
                elif not methods["hydro"] or methods["hydro"] != methods["flow"]:
                    raise ValueError("Expected hydro and flow for each method")
            except (ArithmeticError, ValueError, csv.Error) as error:
                raise ValueError(f"{path} line {reader.line_num} — {error}") from error
    if not summaries:
        raise ValueError("Expected at least one wet projection file")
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
