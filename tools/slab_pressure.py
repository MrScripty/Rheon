"""Audit voxel_interface_accuracy --pressure-study histories at 16 ms.

    python3 -B tools/slab_pressure.py RUN.csv [MORE.csv ...] > summary.csv

Each file contains one method on one clock. Delta means nested minus
uniform. Force impulses use the accepted interval loads. The signed
interface impulses and works already include dt. Pressure iteration
residual speeds divided by dt are in m/s². They measure the missing
velocity increment, distinct from the error against the uniform grid.
Only matched files carry the five pressure mass columns. The summary
reports zeros in those columns for the other methods.
No accuracy criterion is imposed on either physical solution.
"""

import argparse
import csv
import math
from pathlib import Path
import sys

import bracket_moment as bracket


DURATION_S = .016
SCHEDULES = {DURATION_S/n: n for n in (8, 16, 32, 64)}
MODES = ("cycle", "span", "slope", "matched")
RUN = (*bracket.RUN, "mode", "dt_s")
RESIDUALS = ("mean_max_m_s", "mean_rms_m_s", "subface_max_m_s", "subface_rms_m_s")
IMPULSE = ("target_x_ns", "applied_x_ns", "residual_x_ns")
WORK = (
    "mean_work_j", "subface_applied_j", "subface_residual_j", "trace_j", "returned_j",
    "staggered_j", "extra_j", "stored_residual_j", "paired_residual_j",
)
CHECKS = ("flux_error_m3_s", "divergence_s_inv")
DELTAS = ("mean_delta_rms_m_s", "variation_delta_rms_m_s")
ABS_TOTALS = ("residual_x_ns", "stored_residual_j", "paired_residual_j")
HEADER = (*bracket.HEADER, *RESIDUALS, *IMPULSE, *WORK, *CHECKS, *DELTAS)
MASS_WORK = ("mass_stored_j", "mass_paired_j", "mass_target_j")
MASS_PEAKS = ("mass_max_m_s", "mass_net_ns")
MATCHED_HEADER = (*HEADER, *MASS_WORK, *MASS_PEAKS)
SUMMARY = (
    *RUN, "steps", *(f"sum_{k}" for k in (*IMPULSE, *WORK)),
    *(f"sum_abs_{k}" for k in ABS_TOTALS),
    *(f"peak_{k}" for k in (*bracket.NORMS, *DELTAS, *RESIDUALS, *CHECKS)),
    *(f"final_{k}" for k in (*bracket.NORMS, *DELTAS)),
    *(f"peak_{k}2" for k in RESIDUALS),
    *(f"{kind}_delta_{k}" for kind in ("rms", "peak_abs", "final") for k in bracket.LOADS),
    *(f"{kind}{k}s" for kind in ("uniform_", "nested_", "delta_") for k in bracket.LOADS),
    "uniform_elapsed_s", "nested_elapsed_s",
    *(f"sum_{k}" for k in MASS_WORK), *(f"peak_{k}" for k in MASS_PEAKS),
)


def parse(cells, step, header=HEADER):
    if len(cells) != len(header):
        raise ValueError(f"Expected complete pressure study step {step}")
    row = dict(zip(header, cells, strict=True))
    if row["backend"] not in ("cpu-mg", "cuda-mg") or row["mode"] not in MODES:
        raise ValueError("Unknown pressure study backend or method")
    if (row["mode"] == "matched") != (header == MATCHED_HEADER):
        raise ValueError("Pressure mass columns required only for matched")
    for key, value in row.items():
        if key in ("backend", "mode"):
            continue
        if not value.isascii() or value.strip() != value or "_" in value:
            raise ValueError(f"Malformed {key}")
        if key in ("fine_n", "passes", "step", "interior_faces", "interface_faces"):
            if not value.isdigit():
                raise ValueError(f"Expected nonnegative integer for {key}")
            row[key] = int(value)
        else:
            try:
                row[key] = float(value)
            except ValueError as error:
                raise ValueError(f"Malformed {key}") from error
            if not math.isfinite(row[key]):
                raise ValueError(f"Nonfinite {key}")
    if row["fine_n"] not in range(32, 129, 16) or not 1 <= row["passes"] <= 32:
        raise ValueError("Invalid fine_n or passes")
    dt = row["dt_s"]
    if dt not in SCHEDULES or row["step"] != step or step > SCHEDULES[dt]:
        raise ValueError("Invalid pressure study schedule or step")
    # Rust accumulates accepted durations. Use the producer's clock check.
    time = step*dt
    if abs(row["time_s"] - time) > step*sys.float_info.epsilon*time:
        raise ValueError("Incorrect pressure study clock")
    if min(row["uniform_step_s"], row["nested_step_s"]) <= 0:
        raise ValueError("Expected positive elapsed step times")
    for keys in (bracket.REFERENCE, bracket.LOADS):
        pressure, viscous, drag = (row[k] for k in keys)
        expected = pressure + viscous
        if not math.isfinite(expected) or abs(expected-drag) > 2*math.ulp(expected):
            raise ValueError(f"Inconsistent {keys[2]} with pressure and viscous force")
    return row


def norms(r):
    if not 0 <= r["divergence_s_inv"] <= 1e-8 or r["flux_error_m3_s"] < 0:
        raise ValueError("Invalid divergence or flux error")
    if r["mode"] == "matched" and any(r[k] < 0 for k in MASS_PEAKS):
        raise ValueError("Negative mass residual speed or net impulse")
    for region in ("interior", "interface", "mean", "subface"):
        rms = r[region+"_rms_m_s"]
        peak = r[region+"_max_m_s"]
        # Mean residuals are sampled once per four-face tile. The two
        # artificial planes have equal areas, unlike the interior cuts.
        if not 0 <= rms <= peak*(1+2e-11 if region in ("mean", "subface") else 1):
            raise ValueError(f"Invalid {region} RMS or maximum")
        if region != "interior":
            count = r["interface_faces"] // (4 if region == "mean" else 1)
            if peak > math.sqrt(count)*rms*(1+2e-11):
                raise ValueError(f"Impossible {region} peak for RMS and sample count")
    mean, variation = (r[k] for k in DELTAS)
    if min(mean, variation) < 0 or not math.isclose(
            math.hypot(mean, variation), r["interface_rms_m_s"], rel_tol=2e-12):
        raise ValueError("Invalid interface RMS decomposition")


def balance(label, *terms, roundoff=0.):
    # Allow for independent sums of up to 2*128² faces. Scale by
    # contributions before cancellation, not by the net residual.
    if abs(math.fsum(terms)) > roundoff + 2e-11*max(map(abs, terms)):
        raise ValueError(f"Inconsistent {label}")


def budgets(r):
    target, applied_ns, residual = (r[k] for k in IMPULSE)
    balance("normal impulse", target, -applied_ns, -residual)
    # Two square metres times 3/4 of the parent spacing at unit density.
    if abs(residual) > (3/r["fine_n"])*r["mean_rms_m_s"]*(1+2e-11):
        raise ValueError("Normal impulse exceeds RMS bound")
    mean, applied, sub, trace, returned, staggered, extra, stored, paired = (r[k] for k in WORK)
    if extra != (2*applied if r["mode"] in ("span", "matched") else 0.):
        raise ValueError("Unexpected extra normal work")
    mass_stored, mass_paired, mass_target = (
        (r[k] for k in MASS_WORK) if r["mode"] == "matched" else (0., 0., 0.))
    balance("stored work", stored, -mean, -sub, -trace, -extra, staggered, mass_stored)
    if r["mode"] == "slope":
        if returned or staggered or paired != stored:
            raise ValueError("Unexpected slope transfer or paired work")
    else:
        balance("returned trace work", returned, -trace)
        balance("paired transfer work", paired, -stored, -staggered, returned, extra,
                -mass_stored, -mass_target, mass_paired)
        # The paired residual is formed after cancelling two independently
        # integrated traces and the variation work. At high pass counts all
        # remaining terms can be much smaller than those reductions.
        scale = max(abs(trace), abs(returned), abs(applied), abs(extra))
        budget = r["interface_faces"]*sys.float_info.epsilon*scale
        balance("paired residual work", paired, -mean, -sub, -mass_target, mass_paired,
                roundoff=budget)


def load(path) -> list[dict]:
    """Return the checked steps of one pressure study in accepted order."""
    rows = []
    with Path(path).open(encoding="utf-8", newline="") as stream:
        reader = csv.reader(stream, strict=True)
        try:
            header = tuple(next(reader, ()))
            if header not in (HEADER, MATCHED_HEADER):
                raise ValueError("Expected the pressure study CSV header")
            for cells in reader:
                row = parse(cells, len(rows)+1, header)
                if not rows:
                    expected = bracket.geometry(row["fine_n"], periodic_slab=True)
                    for key, value in zip(bracket.WEIGHTS, expected, strict=True):
                        if not math.isclose(row[key], value, rel_tol=0., abs_tol=2e-11):
                            raise ValueError(f"Incorrect bracket {key}")
                elif any(row[k] != rows[0][k] for k in (*RUN, *bracket.WEIGHTS)):
                    raise ValueError("Changed method, controls or geometry")
                norms(row)
                budgets(row)
                rows.append(row)
            if not rows or len(rows) != SCHEDULES[rows[0]["dt_s"]]:
                raise ValueError("Incomplete pressure study")
        except (ValueError, ArithmeticError, csv.Error) as error:
            raise ValueError(f"{path} line {reader.line_num} — {error}") from error
    return rows


def summarize(rows):
    """Reduce one checked equal-step history. All values use SI units."""
    result = {k: rows[0][k] for k in RUN}
    result["steps"] = len(rows)
    dt = result["dt_s"]
    for k in (*IMPULSE, *WORK):
        result["sum_"+k] = math.fsum(r[k] for r in rows)
    for k in ABS_TOTALS:
        result["sum_abs_"+k] = math.fsum(abs(r[k]) for r in rows)
    for k in (*bracket.NORMS, *DELTAS, *RESIDUALS, *CHECKS):
        result["peak_"+k] = max(r[k] for r in rows)
    for k in (*bracket.NORMS, *DELTAS):
        result["final_"+k] = rows[-1][k]
    for k in RESIDUALS:
        result["peak_"+k+"2"] = result["peak_"+k] / dt
    for k in bracket.LOADS:
        delta = [r[k] - r["uniform_"+k] for r in rows]
        result["rms_delta_"+k] = math.hypot(*delta)/math.sqrt(len(rows))
        result["peak_abs_delta_"+k] = max(map(abs, delta))
        result["final_delta_"+k] = delta[-1]
        result["uniform_"+k+"s"] = math.fsum(r["uniform_"+k]*dt for r in rows)
        result["nested_"+k+"s"] = math.fsum(r[k]*dt for r in rows)
        result["delta_"+k+"s"] = math.fsum(x*dt for x in delta)
    for kind in ("uniform", "nested"):
        result[kind+"_elapsed_s"] = math.fsum(r[kind+"_step_s"] for r in rows)
    matched = result["mode"] == "matched"
    for k in MASS_WORK:
        result["sum_"+k] = math.fsum(r[k] for r in rows) if matched else 0.
    for k in MASS_PEAKS:
        result["peak_"+k] = max(r[k] for r in rows) if matched else 0.
    if any(not math.isfinite(v) for k, v in result.items() if k not in ("backend", "mode")):
        raise ValueError("Nonfinite pressure study summary")
    return result


def audit(paths) -> list[dict]:
    """Compare matched uniform controls irrespective of method and pass count."""
    results = []
    controls = {}
    for path in paths:
        rows = load(path)
        key = tuple(rows[0][k] for k in ("backend", "fine_n", "gx_m_s2", "dt_s"))
        reference = [tuple(r[k] for k in bracket.REFERENCE) for r in rows]
        if controls.setdefault(key, reference) != reference:
            raise ValueError(f"{path} — Changed matched uniform force history")
        try:
            results.append(summarize(rows))
        except (ValueError, ArithmeticError) as error:
            raise ValueError(f"{path} — {error}") from error
    if not results:
        raise ValueError("Expected at least one pressure study")
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("inputs", type=Path, nargs="+")
    args = parser.parse_args()
    try:
        rows = audit(args.inputs)
    except (OSError, ValueError, ArithmeticError) as error:
        parser.error(str(error))
    writer = csv.DictWriter(sys.stdout, SUMMARY, lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)


if __name__ == "__main__":
    main()
