"""Verify each interval of the periodic 3D channel against the 1D slab model.

    python3 -B tools/stokes_channel.py RUN.csv [MORE.csv ...] > summary.csv

Each file contains a half-cell and a quadratic cycle, in that order.
The velocity error uses interval endpoints, the wall stress uses starts.
RMS errors are averaged in quadrature over time. Energy and impulse
transfers are totals over the physical 5h by 4h section. The final energy
and momentum are reported alongside peak defects. Symmetry makes every
axis and backend share the same controls. The CSV cannot certify which
axis or backend actually ran.
"""

import argparse
import csv
import math
from pathlib import Path
import sys

from stokes_wall import MU, PERIOD, RHO, diffusion, strain_loss, target


RUN = ("backend", "n", "steps", "axis")
KEY = (*RUN, "rule")
DEFECTS = ("impulse_defect_ns", "work_defect_j", "viscous_defect_j")
HEADER = (
    *KEY,
    "step",
    "iterations",
    "time_s",
    "amplitude",
    "speed_rms_m_s",
    "speed_max_m_s",
    "normal_max_m_s",
    "cross_max_m_s",
    "low_pa",
    "high_pa",
    "low_exact_pa",
    "high_exact_pa",
    "bound_s_inv",
    "divergence_s_inv",
    "pressure_max_pa",
    "before_j",
    "viscous_j",
    "after_j",
    "dissipation_w",
    "explicit_j",
    "body_j",
    "before_ns",
    "after_ns",
    "body_ns",
    *DEFECTS,
)
ZERO = ("normal_max_m_s", "cross_max_m_s", "divergence_s_inv", "pressure_max_pa")
PEAK = (*ZERO, "bound_s_inv")
TOTAL = ("explicit_j", "body_j", "body_ns")
SUMMARY = (
    *KEY,
    "dt_s",
    "iterations",
    "speed_rms_m_s",
    "speed_max_m_s",
    "low_wall_rms_pa",
    "low_wall_max_pa",
    "high_wall_rms_pa",
    "high_wall_max_pa",
    *PEAK,
    "stability_number",
    *DEFECTS,
    "dissipation_j",
    *TOTAL,
    "after_j",
    "after_ns",
)


def controls(n, steps):
    """Fixed polynomial profile on equal slabs. No fitting to the run."""
    area = 20 / n**2
    mass = RHO * area / n
    dt = PERIOD / steps
    theta = math.tau / steps
    rate = MU / RHO * n**2
    profile, lap, high = target(n)
    low = high - math.fsum(lap) / n  # integral of the second derivative

    def energy(v):
        return 0.5 * mass * math.fsum(x * x for x in v)

    # Two diagonal strains with row sum 4, four mixed strains with
    # row sum 4. The quadratic closure uses the tripled energy bound.
    for rule, coefficient in (("half-cell", 24), ("quadratic", 72)):
        quadratic = rule == "quadratic"
        old = [0.0] * n
        for k in range(steps):
            a, b = k * theta, (k + 1) * theta
            start, end = math.sin(a), math.sin(b)
            mean = (math.cos(a) - math.cos(b)) / theta
            delta, left, right = diffusion(old, quadratic)
            change = [dt * rate * d for d in delta]
            viscous = [x + d for x, d in zip(old, change, strict=True)]
            drive = [
                (end - start) * x - dt * MU / RHO * mean * d
                for x, d in zip(profile, lap, strict=True)
            ]
            new = [x + d for x, d in zip(viscous, drive, strict=True)]
            err = [y - end * x for y, x in zip(new, profile, strict=True)]
            yield dict(
                rule=rule,
                step=k + 1,
                time_s=(k + 1) * dt,
                amplitude=end,
                speed_rms_m_s=math.hypot(*err) / math.sqrt(n),
                speed_max_m_s=max(map(abs, err)),
                low_pa=MU * n * left,
                high_pa=-MU * n * right,
                low_exact_pa=MU * low * start,
                high_exact_pa=-MU * high * start,
                bound_s_inv=coefficient * rate,
                before_j=energy(old),
                viscous_j=energy(viscous),
                after_j=energy(new),
                dissipation_w=MU * n * area * strain_loss(old, quadratic),
                explicit_j=energy(change),
                body_j=mass
                * math.fsum(
                    d * (x + 0.5 * d) for x, d in zip(viscous, drive, strict=True)
                ),
                before_ns=mass * math.fsum(old),
                after_ns=mass * math.fsum(new),
                body_ns=mass * math.fsum(drive),
            )
            old = new


def parse(cells):
    if len(cells) != len(HEADER):
        raise ValueError("Expected a complete channel interval")
    row = dict(zip(HEADER, cells, strict=True))
    if row["backend"] not in ("cpu-mg", "cuda-mg") or row["axis"] not in (
        "x",
        "y",
        "z",
    ):
        raise ValueError("Unknown backend or axis")
    for name in ("n", "steps", "step", "iterations"):
        if not row[name].isascii() or not row[name].isdigit():
            raise ValueError(f"Malformed {name}")
        row[name] = int(row[name])
    if not 4 <= row["n"] <= 256 or not 4 <= row["steps"] < 2**64:
        raise ValueError("Invalid grid edge or step count")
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


def check(row, expected, prev):
    if not expected or (row["rule"], row["step"]) != (
        expected["rule"],
        expected["step"],
    ):
        raise ValueError("Missing, repeated or out-of-order rule or step")
    dt, area = PERIOD / row["steps"], 20 / row["n"] ** 2
    if not 0 < dt * row["bound_s_inv"] <= 1:
        raise ValueError("Unstable or invalid strain bound")
    for name in ("iterations", *ZERO):
        if row[name] != 0:
            raise ValueError(f"Expected zero {name} in parallel shear")
    for name in (
        "speed_rms_m_s",
        "speed_max_m_s",
        "before_j",
        "viscous_j",
        "after_j",
        "dissipation_w",
        "explicit_j",
        *DEFECTS,
    ):
        if row[name] < 0:
            raise ValueError(f"Negative {name}")
    if row["speed_rms_m_s"] > row["speed_max_m_s"]:
        raise ValueError("Velocity RMS exceeds its peak")
    # The prior observation and the viscous stage may sum the same
    # velocities in different orders. The work report uses the former.
    start_j = prev["after_j"] if row["step"] > 1 else 0.0
    start_ns = prev["after_ns"] if row["step"] > 1 else 0.0
    if not math.isclose(row["before_j"], start_j, rel_tol=1e-12):
        raise ValueError("Discontinuous before_j")
    if row["before_ns"] != start_ns:
        raise ValueError("Discontinuous before_ns")
    # Absolute floors protect sign reversals. Extensive quantities use
    # the same per-area floors even as the transverse section shrinks.
    for name, value in expected.items():
        if name in ("rule", "step"):
            continue
        floor = 2e-17
        tolerance = 2e-10
        if name in ("time_s", "amplitude", "bound_s_inv"):
            tolerance = 2e-13
            if name == "amplitude":
                floor = 8 * math.ulp(1.0)  # Rounding the phase near a reversal.
        elif name == "explicit_j":
            floor = area * 1e-24
        elif name.endswith("_ns"):
            floor = area * 2e-16
        elif name.endswith(("_j", "_w")):
            floor = area * 2e-19
        if row["step"] == 1 and value == 0:  # At rest before forcing.
            floor = 0
        if not math.isclose(row[name], value, rel_tol=tolerance, abs_tol=floor):
            raise ValueError(f"Wrong {name}, expected {value}, got {row[name]}")
    # Reconstruct defects from the reported values independently of the
    # slab controls. Allow roundoff in the order of summation.
    impulse = dt * area * (row["low_pa"] + row["high_pa"])
    loss = dt * row["dissipation_w"]
    terms = (
        (row["after_ns"], -row["before_ns"], -row["body_ns"], impulse),
        (row["after_j"], -start_j, loss, -row["explicit_j"], -row["body_j"]),
        (row["viscous_j"], -row["before_j"], loss, -row["explicit_j"]),
    )
    for name, values in zip(DEFECTS, terms, strict=True):
        scale = max(map(abs, values))
        if row[name] > 1e-10 * scale or abs(
            abs(math.fsum(values)) - row[name]
        ) > 8 * math.ulp(scale):
            raise ValueError(f"Inconsistent {name}")


def audit(paths):
    """Check complete paired histories before returning any intervals."""
    rows, seen = [], set()
    for path in paths:
        with Path(path).open(encoding="utf-8", newline="") as stream:
            reader = csv.reader(stream, strict=True)
            try:
                if tuple(next(reader, ())) != HEADER:
                    raise ValueError("Invalid channel history header")
                run = previous = None
                for cells in reader:
                    row = parse(cells)
                    key = tuple(row[k] for k in RUN)
                    if run is None:
                        if key in seen:
                            raise ValueError("Duplicate channel run")
                        seen.add(key)
                        run = key
                        reference = controls(row["n"], row["steps"])
                    elif key != run:
                        raise ValueError("Changed backend, grid, steps or axis")
                    check(row, next(reference, None), previous)
                    previous = row
                    rows.append(row)
                if not run or next(reference, None):
                    raise ValueError("Incomplete pair of channel cycles")
            except (ArithmeticError, ValueError, csv.Error) as error:
                raise ValueError(f"{path} line {reader.line_num} — {error}") from error
    if not rows:
        raise ValueError("Expected at least one channel run")
    return rows


def summaries(rows):
    """Reduce the verified intervals to one row per rule and run."""
    groups = {}
    for row in rows:
        groups.setdefault(tuple(row[k] for k in KEY), []).append(row)
    results = []
    for history in groups.values():
        last = history[-1]
        dt = PERIOD / last["steps"]
        result = {name: last[name] for name in (*KEY, "after_j", "after_ns")}
        result["dt_s"] = dt
        result["iterations"] = sum(r["iterations"] for r in history)
        result["speed_rms_m_s"] = math.hypot(
            *(r["speed_rms_m_s"] for r in history)
        ) / math.sqrt(len(history))
        for wall in ("low", "high"):
            errors = [r[f"{wall}_pa"] - r[f"{wall}_exact_pa"] for r in history]
            result[f"{wall}_wall_rms_pa"] = math.hypot(*errors) / math.sqrt(len(errors))
            result[f"{wall}_wall_max_pa"] = max(map(abs, errors))
        for name in ("speed_max_m_s", *PEAK, *DEFECTS):
            result[name] = max(r[name] for r in history)
        result["stability_number"] = dt * result["bound_s_inv"]
        result["dissipation_j"] = dt * math.fsum(r["dissipation_w"] for r in history)
        for name in TOTAL:
            result[name] = math.fsum(r[name] for r in history)
        results.append({name: result[name] for name in SUMMARY})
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
