"""Compare the open square prism with an independent finite element history.

Run prism_history.py REFERENCE.csv PRODUCTION.csv. All forces are X components
on a one-metre span. Each production interval uses the mean of the matching
reference intervals. Pressure and shear use direct surface integrals. Both
drag estimates use the weak force from the independent momentum equation.
"""

import argparse
import csv
import json
import math
from pathlib import Path

REFERENCE = (
    "divisions,grading,steps,shift_m,step,time_s,dt_s,pressure_n,shear_n,"
    "weak_drag_n,inlet_m3,outlet_m3,divergence_m2_s"
).split(",")
PRODUCTION = (
    "backend,n,steps,scheme,shift_x_cells,step,time_s,dt_s,pressure_n,shear_n,"
    "applied_pressure_n,normal_n,constrained_shear_n,dual_blocked_n,closure_ns,"
    "divergence_s_inv,iterations,momentum_before_ns,momentum_after_ns,transport_ns,"
    "dual_exterior_ns,prescribed_change_ns,exterior_pressure_ns,exterior_viscosity_ns,"
    "inlet_m3,outlet_m3,backflow_m3,lift_n,span_force_n"
).split(",")
RAMP = 1 / 16
TARGET = 0.25


def _value(key, text, step, fractional_shift):
    if key in ("backend", "scheme", "shape"):
        return text
    try:
        if not text.isascii() or "_" in text or text.strip() != text:
            raise ValueError
        if key in ("n", "divisions", "steps", "step", "iterations") or (
            key == "shift_x_cells" and not fractional_shift
        ):
            return int(text)
        x = float(text)
        if math.isfinite(x):
            return x
    except ValueError:
        pass
    raise ValueError(f"Invalid {key} at step {step}")


def _read(path, fields, min_steps, max_steps):
    """Require one complete, fixed-clock run, including all metadata on each row."""
    metadata = fields[: fields.index("step")]
    cut = "min_wet_fraction" in fields
    if cut:
        metadata += ["shape", "min_wet_fraction"]
    clock = 0.0
    data = []
    with Path(path).open(encoding="utf-8", newline="") as stream:
        reader = csv.reader(stream, strict=True)
        if next(reader, None) != fields:
            raise ValueError(f"Unexpected header in {path}")
        for step, values in enumerate(reader, 1):
            if len(values) != len(fields):
                raise ValueError(f"Wrong column count at step {step}")
            row = {
                key: _value(key, t, step, cut)
                for key, t in zip(fields, values, strict=True)
            }
            if data and any(row[k] != data[0][k] for k in metadata):
                raise ValueError(f"Changed run settings at step {step}")
            steps = row["steps"]
            if not min_steps <= steps <= max_steps or steps % 2:
                raise ValueError(f"Invalid step count in {path}")
            dt = 2 * RAMP / steps
            clock += dt
            if (
                step > steps
                or row["step"] != step
                or row["dt_s"] != dt
                or (
                    row["time_s"] != clock
                    if cut
                    else abs(row["time_s"] - dt * step) > 1e-13
                )
            ):
                raise ValueError(f"Inconsistent clock at step {step}")
            data.append(row)
    if not data or len(data) != data[0]["steps"]:
        raise ValueError(f"Incomplete history in {path}")
    return data


def _speed(step, steps):
    s = min(1.0, 2 * step / steps)
    return TARGET * s**2 * (3 - 2 * s)


def _check_volumes(row, expected, backflow, tolerance):
    step = row["step"]
    inlet = row["inlet_m3"]
    # At the finest step count the first transported volume is below
    # 10⁻¹² m³. A single absolute tolerance could hide the wrong quadrature.
    if not math.isclose(inlet, expected, rel_tol=1e-10):
        raise ValueError(f"Inconsistent inlet volume at step {step}")
    if (
        backflow < 0
        or row["outlet_m3"] < 0
        or abs(inlet + backflow - row["outlet_m3"]) > tolerance
    ):
        raise ValueError(f"Unbalanced opening volumes at step {step}")


def reference(path):
    """Validate the symmetric, graded half-duct calculation in full span units."""
    data = _read(path, REFERENCE, 4, 8192)
    return _check_reference(data)


def _check_reference(data):
    first = data[0]
    if not (
        2 <= first["divisions"] <= 32
        and 1 <= first["grading"] <= 4
        and abs(first["shift_m"]) <= 0.375
    ):
        raise ValueError("Invalid reference mesh")
    start = 0.0
    for row in data:
        step = row["step"]
        end = _speed(step, row["steps"])
        # Crank–Nicolson integrates the two endpoint fluxes with equal weights.
        dt = row["dt_s"]
        _check_volumes(row, (start + end) * dt / 2, 0.0, 1e-10 * dt)
        if not 0 <= row["divergence_m2_s"] < 1e-9:
            raise ValueError(f"Invalid weak divergence at step {step}")
        start = end
    return data


def _momentum(row, before, start, end):
    step = row["step"]
    if row["momentum_before_ns"] != before:
        raise ValueError(f"Discontinuous momentum at step {step}")
    if abs(row["prescribed_change_ns"] - (end - start) / (2 * row["n"])) > 1e-13:
        raise ValueError(f"Wrong prescribed half-cell impulse at step {step}")
    # Each X section has the imposed flux. Integrating over 2 m gives 2 U
    # at unit density. A divergence defect can act over at most 2 m and 2 m³.
    # With cut faces, this identity holds for the aperture integral.
    # The driver checks that separately from the momentum on wet masses.
    if ("min_wet_fraction" not in row or row["min_wet_fraction"] == 1) and (
        abs(row["momentum_after_ns"] - 2 * end) > 4 * row["divergence_s_inv"] + 1e-12
    ):
        raise ValueError(f"Inconsistent integrated momentum at step {step}")

    # Exterior impulses act on fluid. Recover the total reaction on the
    # prism from the staggered boundary fluxes and change of fluid momentum.
    impulse = math.fsum(
        (
            before,
            -row["momentum_after_ns"],
            row["dual_exterior_ns"],
            row["prescribed_change_ns"],
            row["exterior_pressure_ns"],
            row["exterior_viscosity_ns"],
        )
    )
    row["drag_n"] = row["pressure_n"] + row["shear_n"]
    # The effective viscous reaction includes the normal constraint and
    # removes the tangential load on velocities that were held fixed.
    row["applied_shear_n"] = (
        row["shear_n"] + row["normal_n"] + row["constrained_shear_n"]
    )
    row["applied_drag_n"] = (
        row["applied_pressure_n"] + row["applied_shear_n"] - row["dual_blocked_n"]
    )
    # closure_ns is the largest absolute defect across all three components.
    if abs(row["applied_drag_n"] * row["dt_s"] - impulse) > row["closure_ns"] + 1e-13:
        raise ValueError(f"Inconsistent X momentum closure at step {step}")


def production(path):
    """Check the voxel driver and add surface and effective momentum reactions."""
    data = _read(path, PRODUCTION, 2, 4096)
    return _check_production(data)


def _check_production(data, *, extra_schemes=()):
    first = data[0]
    schemes = ("donor", "centered", *extra_schemes)
    if first["backend"] not in ("cpu-mg", "cuda-mg") or first["scheme"] not in schemes:
        raise ValueError("Unsupported voxel backend or scheme")
    n = first["n"]
    if not (
        8 <= n <= 128
        and n % 8 == 0
        and 2 - 5 * n // 8 <= first["shift_x_cells"] <= 9 * n // 8 - 2
    ):
        raise ValueError("Invalid prism grid or placement")
    before = start = 0.0
    for row in data:
        step, steps = row["step"], row["steps"]
        if not (
            0 <= row["closure_ns"] <= 1e-10
            and 0 <= row["divergence_s_inv"] <= 1e-7
            and 0 <= row["iterations"] <= 2000
            and abs(row["lift_n"]) <= 1e-7
            and abs(row["span_force_n"]) <= 1e-7
        ):
            raise ValueError(f"Failed voxel diagnostics at step {step}")
        end = _speed(step, steps)
        # Simpson's rule is exact on either side of the ramp boundary.
        middle = _speed(step - 0.5, steps)
        volume = (start + 4 * middle + end) * row["dt_s"] / 6
        _check_volumes(row, volume, row["backflow_m3"], 1e-10)
        _momentum(row, before, start, end)
        before, start = row["momentum_after_ns"], end
    return data


def _mean(values):
    result = math.fsum(values) / len(values)
    if not math.isfinite(result):
        raise ValueError("Nonfinite interval force")
    return result


def _percent(error, scale):
    if scale == 0:
        return None
    value = 100 * error / abs(scale)
    if not math.isfinite(value):
        raise ValueError("Nonfinite relative force error")
    return value


def _metrics(rows, field, target):
    """Use |reference mean| for mean metrics and RMS reference for RMS errors."""
    samples = [r[field + "_n"] for r in rows]
    ref = [r["reference_" + target + "_n"] for r in rows]
    differences = [x - y for x, y in zip(samples, ref, strict=True)]
    mean, expected = _mean(samples), _mean(ref)
    bias = _mean(differences)
    mae = _mean([abs(e) for e in differences])
    rms = math.hypot(*differences) / math.sqrt(len(rows))
    ref_rms = math.hypot(*ref) / math.sqrt(len(rows))
    return dict(
        mean_n=mean,
        reference_mean_n=expected,
        mean_error_n=bias,
        mean_error_pct=_percent(bias, expected),
        abs_mean_error_n=abs(bias),
        abs_mean_error_pct=_percent(abs(bias), expected),
        mean_abs_error_n=mae,
        mean_abs_error_pct=_percent(mae, expected),
        rms_error_n=rms,
        rms_error_pct=_percent(rms, ref_rms),
        impulse_ns=mean * RAMP,
        reference_impulse_ns=expected * RAMP,
    )


def _window(rows):
    return {
        field: _metrics(rows, field, field.split("_")[-1])
        for field in (
            "pressure",
            "shear",
            "drag",
            "applied_pressure",
            "applied_shear",
            "applied_drag",
            "direct_drag",
        )
    }


def compare(reference_path, production_path):
    """Average reference loads over complete matching production intervals."""
    ref = reference(reference_path)
    data = production(production_path)
    return _compare(ref, data)


def _compare(ref, data, bands=()):
    trial, mesh = data[0], ref[0]
    if abs(mesh["shift_m"] - trial["shift_x_cells"] / trial["n"]) > 1e-13:
        raise ValueError("Prism locations differ")
    ratio, remainder = divmod(len(ref), len(data))
    if remainder:
        raise ValueError(
            "Reference step count must be a multiple of the production count"
        )
    for i, row in enumerate(data):
        block = ref[i * ratio : (i + 1) * ratio]
        row["reference_pressure_n"] = _mean([r["pressure_n"] for r in block])
        row["reference_shear_n"] = _mean([r["shear_n"] for r in block])
        row["reference_drag_n"] = _mean([r["weak_drag_n"] for r in block])
        for name in bands:
            row["reference_" + name] = _mean([r[name] for r in block])
        row["direct_drag_n"] = row["reference_pressure_n"] + row["reference_shear_n"]
    split = len(data) // 2
    return dict(
        backend=trial["backend"],
        n=trial["n"],
        steps=trial["steps"],
        scheme=trial["scheme"],
        shift_x_cells=trial["shift_x_cells"],
        divisions=mesh["divisions"],
        grading=mesh["grading"],
        reference_steps=mesh["steps"],
        shift_m=mesh["shift_m"],
        ramp=_window(data[:split]),
        hold=_window(data[split:]),
        intervals=data,
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path)
    parser.add_argument("production", type=Path)
    args = parser.parse_args()
    try:
        report = compare(args.reference, args.production)
        print(json.dumps(report, indent=2, allow_nan=False))
    except (OSError, ArithmeticError, ValueError, csv.Error) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
