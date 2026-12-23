"""Audit a periodic, translating Taylor–Green vortex history in SI units.

    python3 -B tools/vortex_decay.py RUN.csv [MORE.csv ...] > summary.csv

Supply one complete method per file. Errors are computed minus reference.
Losses are entry minus exit, except projection_loss_j, which accumulates
the reported nonnegative velocity correction. Projection net loss deducts
the signed work. The paired viscous gap is paired loss minus stored loss.
For span and matched, paired energy includes the coarse half-cell mass
for variation in the fine normal velocities. Matched also subtracts
weighted squared differences between adjacent coarse velocity samples.
Residuals and transfer impulses are signed sums. Velocity errors are final
values. Peak drift is the largest Euclidean momentum error over all steps.
No convergence or physical accuracy cutoffs are imposed.
"""

import argparse
import csv
import math
from pathlib import Path
import sys


RUN = ("backend", "n", "steps", "mode", "passes")
PAIRED_MODES = ("moment", "zero-mean", "damped", "affine", "cubic", "combined", "skew", "cycle", "span", "matched")
MODES = ("uniform", "slope", "split", *PAIRED_MODES)
STAGES = ("before_j", "transported_j", "diffused_j", "after_j")
PROJECTION = ("projection_work_j", "projection_loss_j")
MOMENTUM = tuple(f"momentum_{a}_ns" for a in "xyz")
TRANSFER = tuple(f"transfer_{a}_ns" for a in "xyz")
NORMS = ("rms_m_s", "max_m_s", "interface_rms_m_s", "interface_max_m_s")
HEADER = (
    *RUN, "step", "time_s", "dt_s", *STAGES, *("paired_"+k for k in STAGES),
    "dissipation_w", "prescribed_work_j", "explicit_correction_j",
    *PROJECTION, *("paired_"+k for k in PROJECTION), "interface_residual_j", "paired_residual_j",
    *MOMENTUM, *TRANSFER, *NORMS, "divergence_s_inv", "flux_error_m3_s",
)
SUMMARY = (
    *RUN, "dt_s", "initial_sampled_j", "final_sampled_j", "final_continuum_j", "final_j",
    "sampled_error_j", "continuum_error_j", "sampled_loss_j", "continuum_loss_j",
    "loss_j", "transport_loss_j", "viscous_loss_j", "dissipation_j", "prescribed_work_j",
    "explicit_correction_j", *PROJECTION, "projection_net_loss_j", "paired_loss_j",
    "paired_transport_loss_j", "paired_viscous_loss_j", "paired_viscous_gap_j",
    "paired_projection_work_j", "paired_projection_loss_j", "paired_projection_net_loss_j",
    "interface_residual_j", "paired_residual_j", "peak_abs_interface_residual_j",
    "peak_abs_paired_residual_j", *TRANSFER, "peak_drift_ns", *NORMS,
    "peak_divergence_s_inv", "peak_flux_error_m3_s",
)
DURATION_S = 1/16
MASS_KG = .25  # One kilogram per cubic metre in a 1 × 1 × 0.25 m box.
U_M_S = .25
NU_M2_S = 1/256


def energy_j(time_s, n=None, nested=False):
    """Continuum energy, or energy of exact MAC aperture averages at density n."""
    amplitude = .5*math.exp(-8*math.pi**2*NU_M2_S*time_s)
    factor = 1.
    if n is not None:
        # Each tangential average attenuates the mode by sinc(pi/n).
        # The fine and coarse slabs each contribute half the physical mass.
        def squared_sinc(angle):
            return (math.sin(angle)/angle)**2

        factor = squared_sinc(math.pi/n)
        if nested:
            factor = (factor + squared_sinc(2*math.pi/n))/2
    return MASS_KG*(U_M_S**2/2 + amplitude**2*factor/4)


def drift_ns(row):
    return math.hypot(row["momentum_x_ns"] - MASS_KG*U_M_S, row["momentum_y_ns"], row["momentum_z_ns"])


def parse(cells):
    if len(cells) != len(HEADER):
        raise ValueError("Expected a complete vortex row")
    row = dict(zip(HEADER, cells, strict=True))
    if row["backend"] not in ("cpu-mg", "cuda-mg"):
        raise ValueError("Unexpected backend")
    if row["mode"] not in MODES:
        raise ValueError("Unexpected vortex mode")
    for key in ("n", "passes", "steps", "step"):
        value = row[key]
        if not value.isascii() or not value.isdigit():
            raise ValueError(f"Expected a nonnegative integer for {key}")
        row[key] = int(value)
    if row["n"] not in range(16, 257, 8) or not 1 <= row["steps"] <= 4096:
        raise ValueError("Invalid vortex grid or step count")
    passes = (0,) if row["mode"] == "uniform" else range(1, 33)
    if row["passes"] not in passes:
        raise ValueError("Invalid pass count for vortex mode")
    for key in HEADER[6:]:
        value = row[key]
        if not value.isascii() or value.strip() != value or "_" in value:
            raise ValueError(f"Malformed {key}")
        try:
            row[key] = float(value)
        except ValueError as error:
            raise ValueError(f"Malformed {key}") from error
        if not math.isfinite(row[key]):
            raise ValueError(f"Nonfinite {key}")
    return row


def energy_check(actual, expected, label):
    # Independent sums over the staggered masses and the stress assembly
    # round differently. This tolerance concerns bookkeeping only.
    if not math.isfinite(expected) or not math.isclose(actual, expected, rel_tol=2e-11, abs_tol=2e-12):
        raise ValueError(f"Inconsistent {label}")


def check(row, previous):
    dt = DURATION_S/row["steps"]
    step = row["step"]
    if step != (previous["step"]+1 if previous else 1) or step > row["steps"]:
        raise ValueError("Nonconsecutive or excessive vortex steps")
    if abs(row["dt_s"] - dt) > math.ulp(dt) or abs(row["time_s"] - step*dt) > (step+1)*math.ulp(step*dt):
        raise ValueError("Incorrect vortex clock")
    if previous and any(row[k] != previous[k] for k in RUN):
        raise ValueError("Changed method, backend, grid or time controls")
    nested = row["mode"] != "uniform"
    if not nested and any(row[k] for k in (
            "interface_residual_j", "paired_residual_j", "interface_rms_m_s", "interface_max_m_s",
            "flux_error_m3_s")):
        raise ValueError("Uniform run has artificial interface terms")
    if row["mode"] not in PAIRED_MODES:
        if any(row[k] for k in TRANSFER):
            raise ValueError("Unexpected moment transfer")
        if (any(row[k] != row["paired_"+k] for k in (*STAGES, *PROJECTION))
                or row["paired_residual_j"] != row["interface_residual_j"]):
            raise ValueError("Unexpected paired metric difference")

    if not previous:
        energy_check(row["before_j"], energy_j(0., row["n"], nested), "initial sampled energy")
    for prefix in ("", "paired_"):
        if any(row[prefix+k] < 0 for k in (*STAGES, "projection_loss_j")):
            raise ValueError(f"Negative {prefix}energy or projection correction")
        if previous:
            energy_check(row[prefix+"before_j"], previous[prefix+"after_j"], prefix+"energy history")
        change = row[prefix+"after_j"] - row[prefix+"diffused_j"]
        expected = row[prefix+"projection_work_j"] - row[prefix+"projection_loss_j"]
        energy_check(change, expected, prefix+"projection work")
    # The end velocity in each periodic cell is divergence-free to
    # projection tolerance. Pressure gradients telescope on its closed
    # rows. Compare stage work against the independently integrated
    # signed interface residual, including the same velocity metric.
    for prefix, key in (("", "interface_residual_j"), ("paired_", "paired_residual_j")):
        energy_check(row[prefix+"projection_work_j"], -row[key], prefix+"interface work")
    if row["dissipation_w"] < 0 or row["explicit_correction_j"] < 0:
        raise ValueError("Negative dissipation or explicit correction")
    viscous = math.fsum((-dt*row["dissipation_w"], row["prescribed_work_j"], row["explicit_correction_j"]))
    energy_check(row["diffused_j"] - row["transported_j"], viscous, "viscous work")
    # RMS divides the sum over all components by the physical mass.
    # The peak is a component maximum. Interface samples use only X.
    rms = row["rms_m_s"]
    if not 0 <= rms <= math.sqrt(3)*row["max_m_s"]:
        raise ValueError("Invalid velocity RMS or maximum component")
    if not 0 <= row["interface_rms_m_s"] <= row["interface_max_m_s"] <= row["max_m_s"]:
        raise ValueError("Invalid interface RMS or maximum component")
    if row["divergence_s_inv"] < 0 or row["flux_error_m3_s"] < 0:
        raise ValueError("Negative divergence or flux error")

    # The three MAC components each cover the full domain mass. The
    # reported RMS must accommodate both the net impulse difference
    # (Cauchy-Schwarz) and the kinetic norm difference (triangle inequality).
    if drift_ns(row) > MASS_KG*rms + 2e-12:
        raise ValueError("Momentum drift exceeds the velocity norm bound")
    target = energy_j(step*dt, row["n"], nested)
    if abs(math.sqrt(row["after_j"]) - math.sqrt(target)) > math.sqrt(.5*MASS_KG)*rms + 2e-12:
        raise ValueError("Kinetic energy exceeds the velocity norm bound")


def load(path) -> list[dict]:
    """Validate one complete history before exposing typed step measurements."""
    rows = []
    with Path(path).open(encoding="utf-8", newline="") as stream:
        reader = csv.reader(stream, strict=True)
        try:
            if tuple(next(reader, ())) != HEADER:
                raise ValueError("Expected the vortex decay CSV header")
            for cells in reader:
                row = parse(cells)
                check(row, rows[-1] if rows else None)
                rows.append(row)
            if not rows or len(rows) != rows[0]["steps"]:
                raise ValueError("Incomplete vortex history")
        except (ValueError, ArithmeticError, csv.Error) as error:
            raise ValueError(f"{path} line {reader.line_num} — {error}") from error
    return rows


def summarize(rows):
    first, last = rows[0], rows[-1]
    result = {k: first[k] for k in (*RUN, "dt_s")}
    grid = (first["n"], first["mode"] != "uniform")
    initial, sampled = (energy_j(t, *grid) for t in (0., DURATION_S))
    continuum = energy_j(DURATION_S)
    final = last["after_j"]
    result.update(initial_sampled_j=initial, final_sampled_j=sampled, final_continuum_j=continuum,
                  final_j=final, sampled_error_j=final-sampled, continuum_error_j=final-continuum,
                  sampled_loss_j=initial-sampled, continuum_loss_j=energy_j(0.)-continuum)
    result["dissipation_j"] = math.fsum(r["dt_s"]*r["dissipation_w"] for r in rows)
    for key in ("prescribed_work_j", "explicit_correction_j", *TRANSFER):
        result[key] = math.fsum(r[key] for r in rows)
    for prefix, residual in (("", "interface_residual_j"), ("paired_", "paired_residual_j")):
        result[residual] = math.fsum(r[residual] for r in rows)
        result["peak_abs_"+residual] = max(abs(r[residual]) for r in rows)
        for key in PROJECTION:
            result[prefix+key] = math.fsum(r[prefix+key] for r in rows)
        result[prefix+"loss_j"] = first[prefix+"before_j"] - last[prefix+"after_j"]
        for name, before, after in zip(("transport", "viscous", "projection_net"), STAGES[:-1],
                                       STAGES[1:], strict=True):
            result[prefix+name+"_loss_j"] = math.fsum(r[prefix+before]-r[prefix+after] for r in rows)
    result["paired_viscous_gap_j"] = result["paired_viscous_loss_j"] - result["viscous_loss_j"]
    result["peak_drift_ns"] = max(map(drift_ns, rows))
    result.update((k, last[k]) for k in NORMS)
    for key in ("divergence_s_inv", "flux_error_m3_s"):
        result["peak_"+key] = max(r[key] for r in rows)
    if any(not math.isfinite(result[k]) for k in SUMMARY if k not in ("backend", "mode")):
        raise ValueError("Nonfinite vortex summary")
    return result


def audit(paths) -> list[dict]:
    reports = []
    for path in paths:
        rows = load(path)
        try:
            reports.append(summarize(rows))
        except (ValueError, ArithmeticError) as error:
            raise ValueError(f"{path} — {error}") from error
    if not reports:
        raise ValueError("Expected at least one vortex history")
    return reports


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("inputs", type=Path, nargs="+")
    args = parser.parse_args()
    try:
        reports = audit(args.inputs)
    except (OSError, ValueError) as error:
        parser.error(str(error))
    writer = csv.DictWriter(sys.stdout, SUMMARY, lineterminator="\n")
    writer.writeheader()
    writer.writerows(reports)


if __name__ == "__main__":
    main()
