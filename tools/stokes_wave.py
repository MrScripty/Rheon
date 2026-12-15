"""Audit the oscillating channel wave and summarize each wall rule.

    python3 -B tools/stokes_wave.py RUN.csv [MORE.csv ...] > summary.csv

Each file covers one grid, backend and transport scheme. Both rules
run a full 32 ms cycle, half-cell first. Field and shear errors use
interval endpoints. The integrated wall force error uses the start.
Each RMS and the force norm are reduced in quadrature over time.

The history gives scalar errors and an impulse defect norm. This audit
checks their consistency and limits. Reconstructing the errors requires
the fields themselves. The reported kinetic energies bracket viscosity
after transport, so the work identity applies to that stage alone.
"""

import argparse
import csv
import math
from pathlib import Path
import sys


PERIOD = 0.032
RULES = ("half-cell", "quadratic")
RUN = ("backend", "n", "steps", "transport")
KEY = (*RUN, "rule")
RMS = ("speed_rms_m_s", "pressure_rms_pa", "shear_rms_pa", "wall_force_error_n")
PEAK = (
    "speed_max_m_s",
    "normal_max_m_s",
    "pressure_max_pa",
    "shear_max_pa",
    "divergence_s_inv",
    "bound_s_inv",
    "impulse_defect_ns",
)
VISCOUS = ("before_j", "viscous_j", "dissipation_w", "explicit_j")
HEADER = (
    *KEY,
    "step",
    "iterations",
    "time_s",
    "amplitude",
    "speed_rms_m_s",
    "speed_max_m_s",
    "normal_max_m_s",
    "pressure_rms_pa",
    "pressure_max_pa",
    "shear_rms_pa",
    "shear_max_pa",
    "wall_force_error_n",
    "divergence_s_inv",
    "bound_s_inv",
    *VISCOUS,
    "body_j",
    "impulse_defect_ns",
)
SUMMARY = (
    *KEY,
    "dt_s",
    "iterations",
    *RMS,
    *PEAK,
    "stability_number",
    "dissipation_j",
    "explicit_j",
    "body_j",
    "viscous_defect_j",
)


def parse(cells):
    if len(cells) != len(HEADER):
        raise ValueError("Expected a complete wave interval")
    row = dict(zip(HEADER, cells, strict=True))
    if row["backend"] not in ("cpu-mg", "cuda-mg"):
        raise ValueError("Unknown pressure backend")
    if row["transport"] not in ("donor", "centered"):
        raise ValueError("Unknown transport scheme")
    for name in ("n", "steps", "step", "iterations"):
        if not row[name].isascii() or not row[name].isdigit():
            raise ValueError(f"Malformed {name}")
        row[name] = int(row[name])
    if not 16 <= row["n"] <= 256 or row["n"] % 2:
        raise ValueError("Expected an even grid edge from 16 to 256")
    if not 4 <= row["steps"] <= 4096:
        raise ValueError("Invalid step count")
    if not 1 <= row["iterations"] <= 2000:
        raise ValueError("Invalid pressure iteration count")
    for name in HEADER[7:]:
        value = row[name]
        try:
            if not value.isascii() or "_" in value or value.strip() != value:
                raise ValueError
            row[name] = float(value)
        except ValueError:
            raise ValueError(f"Malformed {name}") from None
        if not math.isfinite(row[name]):
            raise ValueError(f"Nonfinite {name}")
    return row


def viscous_defect(row, dt):
    return abs(
        math.fsum(
            (
                row["viscous_j"],
                -row["before_j"],
                dt * row["dissipation_w"],
                -row["explicit_j"],
            )
        )
    )


def shear_limit(n, quadratic, amplitude, speed_peak):
    """Maximum endpoint stress error implied by the velocity errors.

    The tangent speed is proportional to F' for F=x²(1−x)². The first
    two slab means of F' are F(h)/h and (F(2h)−F(h))/h. The wall slopes
    from these means are 2(1−h)² and 2−4h² respectively for the half-cell
    and quadratic rules. The exact slope is 2. Reflection changes signs
    only. The periodic factor is bounded by 0.75+1 on either wall.
    """
    h = 1 / n
    bias = 4 * h**2 if quadratic else 2 * h * (2 - h)
    # Absolute stencil weights amplify each velocity error by at most
    # 2/h or (3.5+0.5)/h. Include μ to obtain a bound in pascals.
    perturbation = (4 if quadratic else 2) * n * speed_peak
    return 0.002 * (perturbation + bias * abs(amplitude) * 0.08 * 1.75)


def check_interval(row, index):
    steps = row["steps"]
    rule, k = divmod(index, steps)
    if rule >= len(RULES) or row["rule"] != RULES[rule] or row["step"] != k + 1:
        raise ValueError("Missing, repeated or out-of-order rule or step")
    dt = PERIOD / steps
    if abs(row["time_s"] - (k + 1) * dt) > 1e-14:
        raise ValueError("Wrong interval endpoint")
    if abs(row["amplitude"] - math.sin(math.tau * (k + 1) / steps)) > 1e-14:
        raise ValueError("Wrong endpoint sine amplitude")
    for name in (*RMS, *PEAK, *VISCOUS):
        if row[name] < 0:
            raise ValueError(f"Negative {name}")
    # Each section contains (n/2)^2 samples. Exclude both fixed X
    # boundaries and count the periodic seam faces once. At the walls
    # collect two tangential components on each side.
    n = row["n"]
    section = (n // 2) ** 2
    counts = ((3 * n - 1) * section, n * section, 4 * section)
    for name, count in zip(RMS[:3], counts, strict=True):
        peak = row[name.replace("_rms_", "_max_")]
        if row[name] > peak:
            raise ValueError(f"{name} exceeds its peak")
        if peak > math.sqrt(count) * row[name] * (1 + 1e-12):
            raise ValueError(f"{name} too small for its peak")
    if row["normal_max_m_s"] > row["speed_max_m_s"]:
        raise ValueError("Normal error exceeds the speed peak")
    limit = shear_limit(
        n, row["rule"] == "quadratic", row["amplitude"], row["speed_max_m_s"]
    )
    if row["shear_max_pa"] > limit + 1e-15:
        raise ValueError("Shear error exceeds the velocity and wall slope bound")
    if row["divergence_s_inv"] > 1e-7:
        raise ValueError("Excessive projected divergence")
    if row["impulse_defect_ns"] > 1e-10:
        raise ValueError("Excessive tangential impulse defect")
    if k == 0 and any(row[name] for name in (*VISCOUS, "wall_force_error_n")):
        raise ValueError("Each cycle must start from rest with zero wall force")

    # The original symmetric strain rows give L = 24 ν/h². The
    # quadratic wall bound on the squared force uses 3L instead.
    bound = (24, 72)[rule] * 0.001 * row["n"] ** 2
    if not math.isclose(row["bound_s_inv"], bound, rel_tol=1e-12):
        raise ValueError("Wrong strain bound for this grid and rule")
    number = dt * row["bound_s_inv"]
    if number > 1:
        raise ValueError("Unstable viscous step")
    before, after = row["before_j"], row["viscous_j"]
    loss, correction = dt * row["dissipation_w"], row["explicit_j"]
    # With fixed walls, 2E_explicit <= dt L (dt D) and the impulse
    # work dt D is bounded by the two velocity norms.
    if correction > 0.5 * number * loss * (1 + 1e-10):
        raise ValueError("Explicit correction exceeds the strain bound")
    if loss > 2 * math.sqrt(before) * math.sqrt(correction) * (1 + 1e-10):
        raise ValueError("Dissipation exceeds the velocity-increment bound")
    if viscous_defect(row, dt) > 1e-10 * max(before, after):
        raise ValueError("Inconsistent viscous energy")
    # Gravity is zero. Signed source work cannot remove more than
    # the entire kinetic energy present just before the acceleration.
    if row["body_j"] < -after * (1 + 1e-10):
        raise ValueError("Body work leaves negative kinetic energy")


def audit(paths):
    """Return numeric intervals after checking each complete run once."""
    rows, seen = [], set()
    for path in paths:
        with Path(path).open(encoding="utf-8", newline="") as stream:
            reader = csv.reader(stream, strict=True)
            try:
                if tuple(next(reader, ())) != HEADER:
                    raise ValueError("Invalid wave history header")
                run = None
                start = len(rows)
                for cells in reader:
                    row = parse(cells)
                    key = tuple(row[k] for k in RUN)
                    if run is None:
                        if key in seen:
                            raise ValueError("Duplicate wave run")
                        seen.add(key)
                        run = key
                    elif run != key:
                        raise ValueError("Changed backend, grid, steps or transport")
                    check_interval(row, len(rows) - start)
                    rows.append(row)
                if run is None or len(rows) - start != len(RULES) * rows[-1]["steps"]:
                    raise ValueError("Incomplete pair of wave cycles")
            except (ArithmeticError, ValueError, csv.Error) as error:
                raise ValueError(f"{path} line {reader.line_num} — {error}") from error
    if not rows:
        raise ValueError("Expected at least one wave run")
    return rows


def summaries(rows):
    """One reduction per backend, grid, step count, transport and rule."""
    groups = {}
    for row in rows:
        groups.setdefault(tuple(row[k] for k in KEY), []).append(row)
    results = []
    for key, history in groups.items():
        result = dict(zip(KEY, key, strict=True))
        dt = PERIOD / result["steps"]
        result["dt_s"] = dt
        result["iterations"] = sum(r["iterations"] for r in history)
        for name in RMS:
            result[name] = math.hypot(*(r[name] for r in history)) / math.sqrt(
                len(history)
            )
        for name in PEAK:
            result[name] = max(r[name] for r in history)
        result["stability_number"] = dt * result["bound_s_inv"]
        result["dissipation_j"] = dt * math.fsum(r["dissipation_w"] for r in history)
        for name in ("explicit_j", "body_j"):
            result[name] = math.fsum(r[name] for r in history)
        result["viscous_defect_j"] = max(viscous_defect(r, dt) for r in history)
        if not all(math.isfinite(result[k]) for k in SUMMARY[len(KEY) :]):
            raise ValueError("Nonfinite wave summary")
        results.append(result)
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
