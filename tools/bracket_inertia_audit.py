"""Compare unit inlet projection and transient pressure with fitted energy bounds.

Pass the reference CSV followed by one voxel_inlet_inertia CSV. Optional
--ramp accepts an unshifted voxel_wall_refinement run with balance,
history and budget CSVs, including the interval-mean inlet. The pressure
from changing the prescribed inlet is linear on this fixed domain.
Other terms still depend on the entire simulated history.
"""

import argparse
import csv
import json
import math
from pathlib import Path

import bracket_pressure_balance as pressure

FROZEN = (
    "backend,n,applied_n,cell_n,linear_n,quadratic_n,inlet_pa,energy_m3,divergence_s_inv,iterations"
).split(",")
REFERENCE = (
    "divisions,grading,wet_cells,lower_m3,upper_m3,width_m3,q1_m3,rt0_m3,"
    "potential_energy_m3,potential_inlet_m3,max_imbalance_m2,max_correction_m2,outlet_error_m2"
).split(",")
METHODS = ("applied", "cell", "linear", "quadratic")


def rows(path, fields):
    with path.open(encoding="utf-8", newline="") as f:
        reader = csv.DictReader(f, strict=True)
        if reader.fieldnames != fields:
            raise ValueError(f"Unexpected header in {path}")
        for row in reader:
            if None in row or any(v is None for v in row.values()):
                raise ValueError(f"Incomplete or extended row in {path}")
            for k in fields:
                if k not in ("backend", "normal"):
                    value = float(row[k])
                    if not math.isfinite(value):
                        raise ValueError(f"Nonfinite {k} in {path}")
                    row[k] = value
            yield row


def reference(path):
    """Intersect all supplied variational intervals, without extrapolation."""
    lo, hi = 0.0, math.inf
    seen = set()
    for row in rows(path, REFERENCE):
        n, g = row["divisions"], row["grading"]
        a, b = row["lower_m3"], row["upper_m3"]
        if not (
            n.is_integer()
            and 1 <= n <= 48
            and 1 <= g <= 3
            and (n, g) not in seen
            and row["wet_cells"] == 29 * n**3
            and 0.08778 < a <= b
            and row["potential_energy_m3"] > 0
            and row["potential_inlet_m3"] > 0
            and row["potential_inlet_m3"] ** 2
            <= (1 + b) * row["potential_energy_m3"] + 2e-12
            and b
            >= 0.42 + 0.21 / (1 - 0.58 * 0.44) + 0.37 / (1 - 0.21 * 0.44) - 1 - 2e-12
            and 0.08778 - 1e-12 <= row["q1_m3"] <= a + 2e-12
            and b <= row["rt0_m3"] + 2e-12
            and 0 <= row["max_imbalance_m2"] <= 1e-13
            and row["max_correction_m2"] >= 0
            and 0 <= row["outlet_error_m2"] <= 2e-12
            and math.isclose(b - a, row["width_m3"], abs_tol=1e-15, rel_tol=1e-12)
            and math.isclose(
                2 * row["potential_inlet_m3"] - row["potential_energy_m3"] - 1,
                row["q1_m3"],
                rel_tol=0.0,
                abs_tol=1e-12,
            )
        ):
            raise ValueError(f"Inconsistent energy bounds at {n} divisions")
        seen.add((n, g))
        lo, hi = max(a, lo), min(b, hi)
    if not seen or hi < lo:
        raise ValueError("Missing or disjoint reference intervals")
    return lo, hi


def projection(path):
    samples = list(rows(path, FROZEN))
    if len(samples) != 1:
        raise ValueError("Expected one inlet projection")
    r = samples[0]
    n = r["n"]
    if not (
        r["backend"] in ("cpu-mg", "cuda-mg")
        and n.is_integer()
        and 8 <= n <= 256
        and r["iterations"].is_integer()
        and 1 <= r["iterations"] <= 2000
        and 0 <= r["divergence_s_inv"] <= 1e-7
        and all(r[key + "_n"] > 0 for key in METHODS)
        and abs(r["inlet_pa"] - 1 - r["cell_n"]) <= 1e-9
        and abs(r["inlet_pa"] - r["energy_m3"]) <= 1e-9
    ):
        raise ValueError(f"Invalid unit inlet result in {path}")
    r["n"], r["iterations"] = int(n), int(r["iterations"])
    return r


def errors(value, bounds):
    """Signed error as % of the unknown true value, with closest/furthest magnitudes."""
    lo, hi = bounds
    low, high = 100 * (value / hi - 1), 100 * (value / lo - 1)
    return dict(
        low_pct=low,
        high_pct=high,
        min_abs_pct=max(0.0, low, -high),
        max_abs_pct=max(abs(low), abs(high)),
    )


def compare(probe, bounds):
    return {method: errors(probe[method + "_n"], bounds) for method in METHODS}


def refinement(coarse, fine, bounds):
    """Compare two predictions with ONE common true force in the interval."""
    if coarse == fine:
        return "unchanged"
    # |fine - t|² - |coarse - t|² is affine in the shared target t.
    delta = [(fine - coarse) * (fine + coarse - 2 * t) for t in bounds]
    if max(delta) < 0:
        return "improved"
    if min(delta) > 0:
        return "worse"
    return "unresolved"


def _increment(probe, row, start, speed, bounds):
    dt = row["dt_s"]
    a = (speed(row["time_s"]) - speed(start)) / dt
    applied = a * probe["applied_n"]
    observed = row["inlet_x_n"]
    if not math.isclose(observed, applied, abs_tol=5e-10, rel_tol=1e-9):
        raise ValueError("Predicted and observed inlet contributions disagree")
    surface = a * probe["linear_n"]
    return dict(
        time_s=row["time_s"],
        dt_s=dt,
        acceleration_m_s2=a,
        lower_n=a * bounds[0],
        upper_n=a * bounds[1],
        applied_inlet_n=observed,
        linear_inlet_n=surface,
        applied_other_n=row["force_n"] - observed,
        linear_other_n=row["total_linear_x_n"] - surface,
        difference_n=observed - applied,
    )


def ramp(folder, probe, bounds):
    run = pressure.analyse(folder)
    if run["edge"] != probe["n"] or any(run["offset_cells"]):
        raise ValueError("Use the unshifted bracket at the same voxel density")
    _, raw, _ = pressure.responses(folder / "balance.csv", columns=pressure.BALANCE)
    target, duration = run["target_m_s"], run["ramp_s"]

    def speed(t):
        s = min(1.0, t / duration)
        return target * s * s * (3 - 2 * s)

    trace = []
    start = 0.0
    for row in raw:
        trace.append(_increment(probe, row, start, speed, bounds))
        start = row["time_s"]
    impulse = math.fsum(v["applied_inlet_n"] * v["dt_s"] for v in trace)
    if not math.isclose(impulse, target * probe["applied_n"], rel_tol=1e-9):
        raise ValueError("Inlet impulse mismatch")
    mean = run["startup"]
    pressure_x = mean["mean_pressure_n"]["total"]
    return dict(
        wall_method=run["wall_method"],
        wall_strips=run["wall_strips"],
        steps=len(trace),
        target_m_s=target,
        ramp_s=duration,
        time_s=start,
        inlet_lower_ns=target * bounds[0],
        inlet_upper_ns=target * bounds[1],
        applied_inlet_ns=impulse,
        linear_inlet_ns=target * probe["linear_n"],
        applied_pressure_ns=duration * mean["mean_force_n"],
        linear_pressure_ns=duration * pressure_x["linear"][0],
        wall_response_ns=duration * mean["mean_wall_n"],
        shear_ns=duration * mean["mean_shear_n"],
        hold_wall_response_n=run["hold"]["mean_wall_n"],
        hold_applied_pressure_n=run["hold"]["mean_force_n"],
        hold_linear_pressure_n=run["hold"]["mean_pressure_n"]["total"]["linear"][0],
        hold_shear_n=run["hold"]["mean_shear_n"],
        max_inlet_difference_n=max(abs(v["difference_n"]) for v in trace),
    ), trace


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path)
    parser.add_argument("projection", type=Path)
    parser.add_argument("--ramp", type=Path)
    args = parser.parse_args()
    try:
        bounds = reference(args.reference)
        probe = projection(args.projection)
        result = dict(bounds_m3=bounds, unit=probe, errors=compare(probe, bounds))
        if args.ramp:
            result["ramp"], result["intervals"] = ramp(args.ramp, probe, bounds)
        print(json.dumps(result, indent=2, allow_nan=False))
    except (OSError, ArithmeticError, ValueError, csv.Error) as e:
        parser.error(str(e))


if __name__ == "__main__":
    main()
