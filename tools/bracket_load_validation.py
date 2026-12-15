"""Compare a 3D voxel bracket against a separately computed fitted solution.

Supply a fitted reference JSON with its adjacent NPZ and one or more
NAME.patches.csv exports from voxel_wall_refinement --patch-work-csv.
The optional strip folders use the earlier pressure-balance format.
All comparisons are numerical, for the unshifted integrated 6+6 ms ramp.
"""

import argparse
import csv
import json
import math
from pathlib import Path

import numpy as np

import bracket_fitted_reference as fitted
import bracket_fitted_regions
import bracket_power
import bracket_pressure_balance
from bracket_startup import same_time


_WINDOWS = ("ramp", "hold")
_COMPONENTS = ("pressure_n", "shear_n", "drag_n", "momentum_n")


def _agree(a, b, what):
    if not math.isclose(a, b, rel_tol=2e-11, abs_tol=2e-12):
        raise ValueError("Inconsistent " + what)


def _clock(rows):
    previous = 0.0
    for row in rows:
        end = row["time_s"]
        if not previous < end or not same_time(previous + row["dt_s"], end):
            raise ValueError("Non-contiguous time intervals")
        previous = end
    if not same_time(previous, 0.012) or not any(
        same_time(r["time_s"], 0.006) for r in rows
    ):
        raise ValueError("Expected a ramp and hold of six milliseconds each")


def reference(path):
    """Recompute window totals and trace forces before assigning reference values."""
    path = Path(path)
    data = json.loads(path.read_text(encoding="utf-8"))
    count, first, steps = (data[k] for k in ("cells_per_band", "first_mm", "steps"))
    dt = fitted.timestep(first / 1000, steps)
    edges, wet = fitted.grid(count, first / 1000)
    rows = data["rows"]
    if (
        len(rows) != steps
        or not math.isfinite(data["inertia_m3"])
        or data["inertia_m3"] <= 0
        or data["half_shape"] != list(wet.shape)
        or data["half_fluid_cells"] != int(wet.sum())
    ):
        raise ValueError("Invalid fitted mesh or clock")
    _clock(rows)
    for r in rows:
        if (
            not same_time(r["dt_s"], dt)
            or not all(map(math.isfinite, r.values()))
            or not 0 <= r["divergence_s_inv"] <= 1e-5
            or not 0 <= r["flux_error_m3_s"] <= 1e-9
            or not 0 <= r["closure_n"] <= 1e-8
            or not 0 <= r["peak_m_s"] * dt <= first * 0.0005
        ):
            raise ValueError("Invalid fitted interval")
        _agree(r["drag_n"], r["pressure_n"] + r["shear_n"], "surface drag")
        _agree(
            r["closure_n"],
            abs(
                r["momentum_n"]
                - r["cell_pressure_n"]
                - r["shear_n"]
                - r["constrained_n"]
            ),
            "reaction",
        )
    with np.load(path.with_suffix(".npz"), allow_pickle=False) as archive:
        if (
            archive["count"].item(),
            archive["first_mm"].item(),
            archive["steps"].item(),
        ) != (count, first, steps):
            raise ValueError("Fitted field metadata disagree with the history")
        for i, w in enumerate(_WINDOWS):
            means = fitted.window(rows[i * steps // 2 : (i + 1) * steps // 2])
            for k, v in means.items():
                _agree(v, data[w][k], w + " " + k)
            groups = bracket_fitted_regions.summarize(
                edges, wet, archive[w + "_ux"], archive[w + "_pa"]
            )
            for k in ("cell_pressure_n", "pressure_n", "shear_n", "drag_n"):
                _agree(
                    math.fsum(v[k] for v in groups["by_face"].values()),
                    means[k],
                    w + " wall " + k,
                )
            data[w].update(groups)
    return data


def strip_case(folder):
    """Reuse checked whole-body histories for runs with implicit wall strips."""
    folder = Path(folder)
    audit = bracket_pressure_balance.analyse(folder)
    if (
        not audit["wall_method"].startswith("edge-strip-forced@")
        or any(audit["offset_cells"])
        or audit["target_m_s"] != 0.1
        or audit["ramp_s"] != 0.006
    ):
        raise ValueError("Expected unshifted forced edge strips with the same ramp")
    rows = []
    with (folder / "budget.csv").open(encoding="utf-8", newline="") as stream:
        for raw, (drag, closure) in zip(
            csv.DictReader(stream),
            bracket_power._momentum(folder / "budget.csv"),
            strict=True,
        ):
            pressure, shear = map(float, (raw["pressure_x_n"], raw["viscous_x_n"]))
            rows.append(
                dict(
                    time_s=float(raw["time_s"]),
                    dt_s=float(raw["dt_s"]),
                    pressure_n=pressure,
                    shear_n=shear,
                    drag_n=pressure + shear,
                    momentum_n=drag,
                    closure_ns=closure,
                )
            )
    _clock(rows)
    out = dict(
        edge=audit["edge"],
        method="edge-strip",
        rows=rows,
        strips=audit["wall_strips"],
        depth_m=audit["strip_depth_m"],
    )
    start = 0.0
    for w, name in zip(_WINDOWS, ("startup", "hold"), strict=True):
        window = audit[name]
        end = start + 0.006
        block = [r for r in rows if start + 1e-14 < r["time_s"] <= end + 1e-14]
        out[w] = {
            k: math.fsum(r[k] * r["dt_s"] for r in block) / 0.006 for k in _COMPONENTS
        }
        _agree(out[w]["drag_n"], window["mean_surface_drag_n"], "strip force")
        start = end
    patches = folder / "patches.csv"
    if patches.exists():
        regions = bracket_power.strip_regions(patches, out["edge"], out["strips"], rows)
        for window in _WINDOWS:
            out[window].update(regions[window])
    return out


def _difference(measured, target):
    return {key: measured[key] - target[key] for key in _COMPONENTS if key in target}


def _local(measured, target):
    """Signed contributions and total variation in local force error."""
    if measured.keys() != target.keys():
        raise ValueError("Different sets of wall regions")
    errors = {}
    for k, m in measured.items():
        _agree(m["area_m2"], target[k]["area_m2"], "wall area")
        errors[k] = _difference(m, target[k])
    return errors


def _coarsen(reference_rows, rows):
    """Integrate interval-mean forces on arbitrary matched physical windows.

    If a voxel boundary cuts a fitted time interval, assign that interval's
    mean uniformly on the overlap. Each reference impulse is used once.
    """
    _clock(rows)
    _clock(reference_rows)
    j = 0
    result = []
    for raw in rows:
        end, dt = raw["time_s"], raw["dt_s"]
        start = end - dt
        weights = []
        while j < len(reference_rows):
            r = reference_rows[j]
            t = r["time_s"]
            duration = min(end, t) - max(start, t - r["dt_s"])
            if duration > 0:
                weights.append((duration, r))
            if t < end or same_time(t, end):
                j += 1
            if t > end or same_time(t, end):
                break
        _agree(math.fsum(d for d, _ in weights), dt, "fitted time coverage")
        result.append(
            {k: math.fsum(d * r[k] for d, r in weights) / dt for k in _COMPONENTS}
        )
    for key in _COMPONENTS:
        _agree(
            math.fsum(r[key] * r["dt_s"] for r in reference_rows),
            math.fsum(v[key] * r["dt_s"] for v, r in zip(result, rows, strict=True)),
            key + " impulse",
        )
    return result


def compare(case, ref):
    """Use fitted momentum drag for both net estimates and traces for components."""
    rows = case["rows"]
    targets = _coarsen(ref["rows"], rows)
    result = {"method": case["method"], "edge": case["edge"], "steps": len(rows)}
    for w in _WINDOWS:
        measured = case[w]
        target = ref[w]
        out = {}
        for key in _COMPONENTS:
            source = "momentum_n" if key == "drag_n" else key
            diff = measured[key] - target[source]
            pairs = [
                (r[key], v[source], r["dt_s"])
                for r, v in zip(rows, targets, strict=True)
                if (r["time_s"] <= 0.006 + 1e-14) == (w == "ramp")
            ]
            _agree(
                math.fsum(a * h for a, _, h in pairs) / 0.006,
                measured[key],
                "voxel mean",
            )
            _agree(
                math.fsum(b * h for _, b, h in pairs) / 0.006,
                target[source],
                "reference mean",
            )
            out[key] = dict(
                mean_n=measured[key],
                target_n=target[source],
                error_n=diff,
                bias_pct=100 * diff / target[source],
                rms_n=math.sqrt(
                    math.fsum((a - b) ** 2 * h for a, b, h in pairs) / 0.006
                ),
            )
        if "by_region" in measured:
            for kind in ("by_face", "by_region"):
                out[kind] = _local(measured[kind], target[kind])
            out["by_face_region"] = {
                k: _local(m, target["by_face_region"][k])
                for k, m in measured["by_face_region"].items()
            }
            out["sum_abs_local_n"] = math.fsum(
                abs(x["drag_n"])
                for f in out["by_face_region"].values()
                for x in f.values()
            )
            out["surface_gap_n"] = measured["drag_n"] - target["drag_n"]
            _agree(
                math.fsum(v["drag_n"] for v in out["by_region"].values()),
                out["surface_gap_n"],
                "regional forces",
            )
        result[w] = out
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path)
    parser.add_argument("patches", type=Path, nargs="*")
    parser.add_argument("--strips", action="append", type=Path, default=[])
    args = parser.parse_args()
    if not args.patches and not args.strips:
        parser.error("Supply at least one patch history or strip directory")
    try:
        ref = reference(args.reference)
        results = [compare(bracket_power.summarize(path), ref) for path in args.patches]
        results.extend(compare(strip_case(f), ref) for f in args.strips)
        print(json.dumps(results, indent=2, allow_nan=False))
    except (
        ArithmeticError,
        KeyError,
        TypeError,
        OSError,
        ValueError,
        csv.Error,
    ) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
