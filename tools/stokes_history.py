"""Check and summarize voxel_cut_stokes bracket histories.

    python3 -B tools/stokes_history.py RUN.csv [MORE.csv ...] > summary.csv
    python3 -B tools/stokes_history.py --material DONOR.csv PLANAR.csv > material.csv

Each file holds a single backend, grid, X shift in cells and step count.
Any nonempty subset of mac, diagonal6 and split6 is accepted. Each method
must cover one complete 8 ms cycle in chronological order. Disjoint method
sets may be supplied in separate files. Nothing is emitted until all pass.

RMS fields, force errors and normal reaction use RMS across equal intervals.
Peak errors, divergence, energy and impulse defects, and the absolute
pressure-work mismatch use maxima. Energy transfers and iteration counts
are totals. after_j is the final kinetic energy. The CSV provides an impulse
defect norm only, so the audit screens that value without recomputing forces.

Use --material for donor, centered, planar and average histories with advection.
The -outer suffix selects the two-sample exterior stress in these histories.
Their before_j is sampled after transport. Only the viscous energy balance
can be checked. body_j is signed work from the extra applied acceleration.
"""

import argparse
import csv
import math
from pathlib import Path
import sys


PERIOD_S = 0.008
METHODS = ("mac", "diagonal6", "split6")
MATERIAL_METHODS = ("donor", "centered", "planar", "average")
OUTER_METHODS = tuple(f"{m}-outer" for m in MATERIAL_METHODS)
TRANSPORT = MATERIAL_METHODS + OUTER_METHODS
RUN = ("backend", "n", "shift_cells", "steps")
KEY = (*RUN, "method")
UNIT = ("unit_rms_m_s", "unit_shear_rms_pa", "unit_shear_max_pa")
RMS = (
    "speed_rms_m_s",
    "pressure_rms_pa",
    "shear_rms_pa",
    "shear_force_error_n",
    "pressure_force_error_n",
    "quadratic_force_error_n",
    "normal_reaction_n",
)
PEAK = (
    "speed_max_m_s",
    "pressure_max_pa",
    "shear_max_pa",
    "divergence_s_inv",
    "bound_s_inv",
    "energy_error_j",
    "impulse_error_ns",
)
TOTAL = ("explicit_j", "body_j", "pressure_j", "flux_j", "projection_loss_j")
HEADER = (
    *KEY,
    "step",
    "iterations",
    "time_s",
    "amplitude",
    "speed_rms_m_s",
    "speed_max_m_s",
    "unit_rms_m_s",
    "pressure_rms_pa",
    "pressure_max_pa",
    "shear_rms_pa",
    "shear_max_pa",
    "unit_shear_rms_pa",
    "unit_shear_max_pa",
    "shear_force_error_n",
    "pressure_force_error_n",
    "quadratic_force_error_n",
    "normal_reaction_n",
    "divergence_s_inv",
    "bound_s_inv",
    "before_j",
    "viscous_j",
    "dissipation_w",
    *TOTAL,
    "after_j",
    "energy_error_j",
    "impulse_error_ns",
)
SUMMARY = (
    *KEY,
    "dt_s",
    "iterations",
    *UNIT,
    *RMS,
    *PEAK,
    "stability_number",
    "dissipation_j",
    *TOTAL,
    "after_j",
    "work_mismatch_j",
)
STOKES_ONLY = {
    "normal_reaction_n",
    "pressure_j",
    "flux_j",
    "projection_loss_j",
    "after_j",
    "energy_error_j",
    "impulse_error_ns",
    "work_mismatch_j",
}
MATERIAL_HEADER = tuple(k for k in HEADER if k not in STOKES_ONLY)
MATERIAL_SUMMARY = tuple(k for k in SUMMARY if k not in STOKES_ONLY)


def parse(cells, *, material=False):
    header = MATERIAL_HEADER if material else HEADER
    kind = "material" if material else "Stokes"
    if len(cells) != len(header):
        raise ValueError(f"Expected a complete {kind} interval")
    r = dict(zip(header, cells, strict=True))
    if r["backend"] not in ("cpu-mg", "cuda-mg"):
        raise ValueError("Unknown pressure backend")
    if r["method"] not in (TRANSPORT if material else METHODS):
        raise ValueError(f"Unknown {kind} method")
    for name in ("n", "steps", "step", "iterations"):
        if not r[name].isascii() or not r[name].isdigit():
            raise ValueError(f"Expected an integer for {name}")
        r[name] = int(r[name])
    for name in ("shift_cells", *header[7:]):
        value = r[name]
        try:
            if not value.isascii() or "_" in value or value.strip() != value:
                raise ValueError
            r[name] = float(value)
        except ValueError:
            raise ValueError(f"Malformed {name}") from None
        if not math.isfinite(r[name]):
            raise ValueError(f"Nonfinite {name}")
    if not 32 <= r["n"] <= 164 or abs(r["shift_cells"]) > 0.5:
        raise ValueError("Invalid grid edge or X shift")
    if not 4 <= r["steps"] <= 4096 or not 1 <= r["step"] <= r["steps"]:
        raise ValueError("Invalid interval or step count")
    if not 1 <= r["iterations"] <= 2000:
        raise ValueError("Invalid iteration count")
    return r


def check_energy(r, dt):
    before, viscous, explicit = r["before_j"], r["viscous_j"], r["explicit_j"]
    dissipation = dt * r["dissipation_w"]
    if min(before, viscous, explicit, r["dissipation_w"]) < 0:
        raise ValueError("Negative kinetic energy or loss")
    # Fixed no-slip walls do no work. In mass-normalized coordinates
    # ||dt K v||²/2 <= dt L (dt v.Kv)/2. For the nonsymmetric wall
    # rule L includes a factor of three. Cauchy-Schwarz gives the other side.
    if explicit > 0.5 * dt * r["bound_s_inv"] * dissipation + 1e-17:
        raise ValueError("Explicit correction exceeds the strain bound")
    if dissipation > 2 * math.sqrt(before) * math.sqrt(explicit) + 1e-17:
        raise ValueError("Dissipation exceeds the velocity-increment bound")
    if abs(math.fsum((viscous, -before, dissipation, -explicit))) > 1e-15:
        raise ValueError("Inconsistent viscous energy")
    if r["method"] in TRANSPORT:
        return
    body, pressure, flux = r["body_j"], r["pressure_j"], r["flux_j"]
    after, lost = r["after_j"], r["projection_loss_j"]
    if min(after, lost) < 0:
        raise ValueError("Negative kinetic energy or loss")
    if abs(math.fsum((after, -viscous, -body, -pressure, lost))) > 1e-15:
        raise ValueError("Inconsistent body and projection energy")
    # Reconstruct the reported signed balance from the two stage budgets.
    change = after - before + dissipation - explicit - body - pressure + lost
    if r["energy_error_j"] > 1e-15 or not math.isclose(
        abs(change), r["energy_error_j"], rel_tol=1e-12, abs_tol=1e-20
    ):
        raise ValueError("Inconsistent interval energy defect")
    if r["impulse_error_ns"] > 1e-11:
        raise ValueError("Excessive impulse defect")
    # The prescribed quadratic is bounded by 5 Pa after removal of a
    # constant gauge. The fluid volume is 1 minus the two solid arms.
    limit = dt * (1 - 0.08778) * r["divergence_s_inv"] * (5 + r["pressure_max_pa"])
    if abs(flux) > limit + 1e-18:
        raise ValueError("Pressure flux work exceeds the divergence bound")
    if abs(pressure) > 2 * math.sqrt(after) * math.sqrt(lost) + 1e-17:
        raise ValueError("Pressure work exceeds the projection increment bound")
    if r["method"] != "mac" and abs(pressure - flux) > 1e-15:
        raise ValueError("Weighted pressure and flux work differ")


def check_interval(r, previous):
    step, steps = r["step"], r["steps"]
    dt = PERIOD_S / steps
    if step != (previous["step"] + 1 if previous else 1):
        raise ValueError("Missing, repeated or out-of-order interval")
    start = previous["time_s"] if previous else 0.0
    if abs(r["time_s"] - (start + dt)) > 1e-16 or abs(r["time_s"] - step * dt) > 1e-14:
        raise ValueError("Interval time does not match the prescribed cycle")
    amplitude = 0 if (2 * step) % steps == 0 else math.sin(math.tau * step / steps)
    if abs(r["amplitude"] - amplitude) > 1e-14:
        raise ValueError("Wrong endpoint sine amplitude")
    if any(r[name] < 0 for name in (*RMS, *PEAK) if name in r):
        raise ValueError("Negative error, reaction or solver metric")
    if min(r[name] for name in UNIT) <= 0:
        raise ValueError("Expected positive unit amplitudes")
    for rms in (*RMS[:3], "unit_shear_rms_pa"):
        if r[rms] > r[rms.replace("_rms_", "_max_")]:
            raise ValueError(f"{rms} exceeds its peak")
    if r["divergence_s_inv"] > 1e-7:
        raise ValueError("Excessive projected divergence")
    if not 0 < dt * r["bound_s_inv"] <= 1:
        raise ValueError("Invalid viscous stability number")
    if previous and r["method"] in METHODS:
        if not math.isclose(
            previous["after_j"], r["before_j"], rel_tol=1e-10, abs_tol=1e-20
        ):
            raise ValueError("Kinetic energy discontinuity")
    if not previous and any(
        r[k]
        for k in (
            "before_j",
            "viscous_j",
            "dissipation_w",
            "explicit_j",
            "shear_force_error_n",
            "normal_reaction_n",
        )
        if k in r
    ):
        raise ValueError("The first interval must start from rest")
    check_energy(r, dt)


def audit(paths, *, material=False):
    """Read complete histories, preserving file and interval order."""
    results, seen, targets, bounds = [], set(), {}, {}
    kind = "material" if material else "Stokes"
    header = MATERIAL_HEADER if material else HEADER
    for path in paths:
        with Path(path).open(encoding="utf-8", newline="") as stream:
            reader = csv.reader(stream, strict=True)
            try:
                if tuple(next(reader, ())) != header:
                    raise ValueError(f"Invalid {kind} history header")
                run, last = None, {}
                for cells in reader:
                    r = parse(cells, material=material)
                    identity = tuple(r[k] for k in RUN)
                    if run is None:
                        run = identity
                    elif run != identity:
                        raise ValueError("Changed backend, grid, shift or step count")
                    method = r["method"]
                    if (*run, method) in seen:
                        raise ValueError(f"Duplicate {kind} history for {method}")
                    check_interval(r, last.get(method))
                    placement = r["n"], r["shift_cells"]
                    unit = tuple(r[k] for k in UNIT)
                    if targets.setdefault(placement, unit) != unit:
                        raise ValueError(
                            "Changed unit velocity or wall stress on the same grid"
                        )
                    # Material runs can use CUDA for bulk strain, with
                    # different rounding. Planar traction changes the rows.
                    # Compare both exterior rules on the quadratic scale.
                    stencil = method.removesuffix("-outer")
                    inertia = (
                        (
                            *placement,
                            r["backend"],
                            "full" if stencil in ("donor", "centered") else stencil,
                        )
                        if material
                        else (*placement, method != "mac")
                    )
                    bound = r["bound_s_inv"]
                    if method in MATERIAL_METHODS:
                        bound = math.nextafter(3 * bound, math.inf)
                    if bounds.setdefault(inertia, bound) != bound:
                        raise ValueError("Changed strain bound for the same inertia")
                    last[method] = r
                    results.append(r)
                if not last:
                    raise ValueError(f"Empty {kind} history")
                for method, row in last.items():
                    if row["step"] != row["steps"]:
                        raise ValueError(f"Incomplete {kind} history for {method}")
                    seen.add((*run, method))
            except (ArithmeticError, ValueError, csv.Error) as error:
                raise ValueError(f"{path} line {reader.line_num} — {error}") from error
    if not results:
        raise ValueError(f"Expected at least one {kind} history")
    return results


def summaries(rows):
    """Reduce the output of audit to one row per method and run."""
    groups = {}
    for r in rows:
        groups.setdefault(tuple(r[k] for k in KEY), []).append(r)
    results = []
    for history in groups.values():
        last = history[-1]
        summary = MATERIAL_SUMMARY if last["method"] in TRANSPORT else SUMMARY
        dt = PERIOD_S / last["steps"]
        row = {name: last[name] for name in (*KEY, *UNIT)}
        row["dt_s"] = dt
        row["iterations"] = sum(r["iterations"] for r in history)
        for name in RMS:
            if name not in summary:
                continue
            row[name] = math.hypot(*(r[name] for r in history)) / math.sqrt(
                len(history)
            )
        for name in PEAK:
            if name in summary:
                row[name] = max(r[name] for r in history)
        row["stability_number"] = dt * row["bound_s_inv"]
        row["dissipation_j"] = dt * math.fsum(r["dissipation_w"] for r in history)
        for name in TOTAL:
            if name in summary:
                row[name] = math.fsum(r[name] for r in history)
        if "after_j" in summary:
            row["after_j"] = last["after_j"]
            row["work_mismatch_j"] = max(
                abs(r["pressure_j"] - r["flux_j"]) for r in history
            )
        if any(not math.isfinite(row[k]) for k in summary[len(KEY) :]):
            raise ValueError("Nonfinite history summary")
        results.append({name: row[name] for name in summary})
    return results


def main():
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("inputs", type=Path, nargs="+")
    parser.add_argument(
        "--material",
        action="store_true",
        help="Audit the full material solver with advection",
    )
    args = parser.parse_args()
    try:
        rows = summaries(audit(args.inputs, material=args.material))
    except (ArithmeticError, OSError, ValueError) as error:
        parser.error(str(error))
    writer = csv.DictWriter(
        sys.stdout, MATERIAL_SUMMARY if args.material else SUMMARY, lineterminator="\n"
    )
    writer.writeheader()
    writer.writerows(rows)


if __name__ == "__main__":
    main()
