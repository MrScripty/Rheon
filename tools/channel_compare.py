"""Check voxel_turbulent_channel output and compare physical time windows.

Use --dns with a directory fetched by channel_dns.py for wall-turbulence
comparisons. Laminar runs use the exact pressure-driven parallel flow.
All quantities use the imposed friction scale u_tau=1 m/s, half-height
1 m, density 1 kg/m³. In particular the measured wall load can differ
from 1 Pa during a transient. No fitted rescaling of profiles is used.
"""

import argparse
import csv
from dataclasses import dataclass, field
import json
import math
from pathlib import Path
from statistics import fmean
import sys

from channel_dns import Sample, load

_VOLUME = 4 * math.tau**2
_METADATA = (
    "backend nx ny nz re_tau init seed amplitude dt_limit_s window_s blocks".split()
)
_WINDOWS = (
    "block start_s end_s steps retries dt_min_s dt_max_s iterations divergence_s_inv "
    "courant impulse_defect_ns bulk_start bulk_end low_pa high_pa before_j after_j "
    "body_j dissipation_j explicit_j advection_loss_j projection_loss_j"
).split()
_MOMENTS = "u v w uu vv ww uv".split()
_HEADER = _METADATA + _WINDOWS + ["j", "y"] + _MOMENTS
_WALE = ["cw", "nu_t_mean", "nu_t_peak"]
_FLUX = ["bulk_target_m_s", "drive_pa_m"]
_BOX = ["lx_m", "lz_m"]
_LAYER = (
    "layer_start layer_end molecular_pa modeled_pa advective_pa pressure_delta".split()
)
_CHECKS = "max_layer_defect max_residual_l2 max_work_defect_j".split()
_FILTER = ["filter_nx", "filter_ny", "filter_nz"]
_BOX_MOMENTS = ["box_" + name for name in _MOMENTS]
_INTEGER = (
    "nx ny nz seed blocks block steps retries iterations j tile_seed device_bytes".split()
    + _FILTER
)


def _require(valid, message):
    if not valid:
        raise ValueError(message)


def _agree(x, y, name):
    _require(math.isclose(x, y, rel_tol=1e-10, abs_tol=2e-9), "Inconsistent " + name)


def _clock(x, y, name):
    # Compare relative to the local clock. A fixed tolerance in seconds
    # could admit fractions of a block in a short simulation.
    _require(abs(x - y) <= 32 * math.ulp(max(abs(x), abs(y))), "Inconsistent " + name)


def _row(reader):
    raw = next(reader, None)
    _require(
        raw is not None and None not in raw and None not in raw.values(),
        "Incomplete channel row",
    )
    for k, v in raw.items():
        if k in ("backend", "init"):
            continue
        if k in _INTEGER:
            raw[k] = int(v)
            _require(0 <= raw[k] < 2**64, "Invalid " + k)
        else:
            raw[k] = float(v)
            _require(math.isfinite(raw[k]), "Nonfinite " + k)
    return raw


def _check_case(r):
    _require(
        r["backend"] in ("cpu-mg", "cuda-mg", "modal", "cuda-fft")
        and (r["backend"] == "cuda-fft") == ("device_bytes" in r)
        and r.get("device_bytes", 1) > 0
        and ("tile_seed" not in r or (r["init"] == "rolls" and r["tile_seed"] == 1))
        and all(8 <= r[k] <= 256 for k in ("nx", "ny", "nz"))
        and r["ny"] % 2 == 0
        and 1 <= r["re_tau"] <= 10000
        and r["init"] in ("laminar", "rolls")
        and 0 <= r["amplitude"] <= 10
        and (r["init"] != "laminar" or r["amplitude"] == 0)
        and 1e-10 <= r["dt_limit_s"] <= 1
        and r["dt_limit_s"] <= r["window_s"] <= 1000
        and 1 <= r["blocks"] <= 65536
        and r.get("cw", 1) >= sys.float_info.min,
        "Invalid channel configuration",
    )
    if "lx_m" in r:
        _agree(r["lx_m"], 4 * math.tau, "streamwise length")
        _agree(r["lz_m"], 1.5 * math.tau, "spanwise length")
    if "filter_ny" in r:
        _require(
            r["filter_ny"] % 2 == 0
            and all(
                r[k] > 0 and r[k.removeprefix("filter_")] % r[k] == 0 for k in _FILTER
            ),
            "Invalid spatial filter counts",
        )
    if "bulk_target_m_s" in r:
        _require(
            r["init"] == "rolls" and r["bulk_target_m_s"] >= sys.float_info.min,
            "Invalid bulk target",
        )


def _check_block(r, block, prev):
    dt = r["window_s"]
    volume = 3 * _VOLUME if "lx_m" in r else _VOLUME
    _require(r["block"] == block, "Out of sequence channel blocks")
    _clock(r["start_s"], (block - 1) * dt, "block start")
    _clock(r["end_s"], block * dt, "block end")
    if prev:
        for left, right in (("after_j", "before_j"), ("bulk_end", "bulk_start")):
            _agree(prev[left], r[right], "window continuity")
    _require(
        r["retries"] <= 7 * r["steps"]
        and 0
        < r["dt_min_s"]
        <= r["dt_max_s"]
        <= r["dt_limit_s"] + 32 * math.ulp(r["end_s"]) * 2
        and r["dt_min_s"] * r["steps"] <= dt * (1 + 1e-9)
        and dt * (1 - 1e-9) <= r["dt_max_s"] * r["steps"]
        and 0 <= r["divergence_s_inv"] <= 1e-7
        and 0 <= r["courant"] <= 0.5 + 1e-10
        and 0
        <= r["impulse_defect_ns"]
        <= 1e-9 * volume * (1 + max(abs(r["bulk_start"]), abs(r["bulk_end"])))
        and 0 <= r.get("nu_t_mean", 0) <= r.get("nu_t_peak", 0) + 1e-14,
        "Invalid clock, stability, closure or eddy statistics",
    )
    _agree(
        r["bulk_end"] - r["bulk_start"],
        dt * (r.get("drive_pa_m", 1) - (r["low_pa"] + r["high_pa"]) / 2),
        "pressure and wall impulse",
    )
    for k in ("before_j", "after_j", "dissipation_j", "explicit_j"):
        _require(r[k] >= 0, "Negative " + k)
    net = math.fsum(
        (
            r["body_j"],
            -r["dissipation_j"],
            r["explicit_j"],
            -r["advection_loss_j"],
            -r["projection_loss_j"],
        )
    )
    _agree((r["after_j"] - r["before_j"]) / volume, net / volume, "kinetic energy")
    if "bulk_target_m_s" in r:
        for k in ("bulk_start", "bulk_end"):
            _agree(r[k], r["bulk_target_m_s"], "controlled speed")


def _central(data):
    u, v, w, uu, vv, ww, uv = data
    var = [uu - u * u, vv - v * v, ww - w * w]
    _require(min(var) >= -1e-10 * max(1, uu, vv, ww), "Negative velocity variance")
    var = [max(0, a) for a in var]
    cov = uv - u * v
    _require(
        abs(cov) <= math.sqrt(var[0] * var[1]) + 1e-8, "Invalid velocity covariance"
    )
    return Sample(u, *var, cov)


@dataclass
class Series:
    config: dict
    blocks: list
    planes: list
    layers: list = field(default_factory=list)
    filtered: list = field(default_factory=list)


def _check_filter(c, plane, rows):
    """Check volume means and positive semidefinite within-box covariance."""
    height = c["ny"] // c["filter_ny"]
    identity = all(c[k] == c[k.removeprefix("filter_")] for k in _FILTER)
    for j, box in enumerate(rows):
        _central(box)
        samples = plane[j * height : (j + 1) * height]
        pooled = tuple(map(fmean, zip(*samples, strict=True)))
        for i in range(7 if identity else 3):
            _agree(pooled[i], box[i], "box " + _MOMENTS[i])
        # The differences in *raw* second moments are exactly the mean
        # within-box variances and covariance because the first moments agree.
        du, dv, dw, duv = (a - b for a, b in zip(pooled[3:], box[3:], strict=True))
        _require(min(du, dv, dw) >= -2e-9, "Box averaging increased a second moment")
        _require(
            abs(duv) <= math.sqrt((max(du, 0) + 2e-9) * (max(dv, 0) + 2e-9)),
            "Invalid within-box covariance",
        )


def _check_layers(r, layers, previous):
    """Sum the X impulse on each slab independently of the solver's check."""
    _require(
        all(r[k] >= 0 for k in _CHECKS) and r["iterations"] == r["steps"],
        "Invalid resident trial diagnostics",
    )
    for key, bulk in (("layer_start", "bulk_start"), ("layer_end", "bulk_end")):
        _agree(fmean(p[key] for p in layers), r[bulk], "layer bulk")
    _agree(layers[0]["molecular_pa"], r["low_pa"], "lower wall shear")
    _require(layers[0]["advective_pa"] == layers[0]["modeled_pa"] == 0, "Wall leakage")
    flux = [math.fsum(p[k] for k in _LAYER[2:5]) for p in layers] + [-r["high_pa"]]
    for j, p in enumerate(layers):
        if previous:
            _agree(p["layer_start"], previous[j]["layer_end"], "layer continuity")
        _agree(p["pressure_delta"], 0, "periodic pressure impulse")
        if "cw" not in r:
            _require(p["modeled_pa"] == 0, "Unexpected modeled shear")
        drive = r.get("drive_pa_m", 1)
        net = drive + (flux[j + 1] - flux[j]) * r["ny"] / 2
        _agree(
            p["layer_end"] - p["layer_start"],
            r["window_s"] * net + p["pressure_delta"],
            "layer momentum",
        )


def read(path):
    """Read complete exports, rejecting an interrupted last window."""
    blocks = []
    planes = []
    layers = []
    filtered = []
    with Path(path).open(encoding="utf8", newline="") as src:
        reader = csv.DictReader(src, strict=True)
        _require(
            reader.fieldnames
            in [
                _HEADER + w + f + b + tile + layer + boxes
                for w in ([], _WALE)
                for f in ([], _FLUX)
                for b in ([], _BOX)
                for tile in ([], ["tile_seed"])
                for layer in ([], _LAYER + _CHECKS + ["device_bytes"])
                for boxes in ([], _FILTER + _BOX_MOMENTS)
            ],
            "Invalid channel CSV header",
        )
        first = _row(reader)
        _check_case(first)
        meta = _METADATA + [
            k
            for k in (
                "cw",
                "bulk_target_m_s",
                *_BOX,
                "tile_seed",
                "device_bytes",
                *_FILTER,
            )
            if k in first
        ]
        config = {k: first[k] for k in meta}
        for block in range(1, first["blocks"] + 1):
            r = first if block == 1 else _row(reader)
            _require(all(r[k] == config[k] for k in meta), "Channel settings changed")
            _check_block(r, block, blocks[-1] if blocks else None)
            keys = _WINDOWS + [
                k for k in (*_WALE[1:], "drive_pa_m", *_CHECKS) if k in first
            ]
            blocks.append({k: r[k] for k in keys})
            plane = []
            section = []
            boxes = []
            for j in range(first["ny"]):
                point = r if j == 0 else _row(reader)
                _require(
                    all(point[k] == r[k] for k in meta + keys),
                    "Inconsistent row metadata",
                )
                _require(point["j"] == j, "Invalid plane order")
                _agree(point["y"], (2 * j + 1) / first["ny"], "wall-normal coordinate")
                values = tuple(point[k] for k in _MOMENTS)
                _central(values)
                plane.append(values)
                if "device_bytes" in r:
                    section.append({k: point[k] for k in _LAYER})
                if "filter_ny" in r:
                    box = tuple(point[k] for k in _BOX_MOMENTS)
                    if j % (r["ny"] // r["filter_ny"]) == 0:
                        boxes.append(box)
                    else:
                        _require(box == boxes[-1], "Inconsistent repeated box row")
            if section:
                _check_layers(r, section, layers[-1] if layers else None)
                layers.append(section)
            if boxes:
                _check_filter(config, plane, boxes)
                filtered.append(boxes)
            if "bulk_target_m_s" in r:
                _agree(
                    fmean(m[0] for m in plane), r["bulk_target_m_s"], "mean bulk speed"
                )
            planes.append(plane)
        _require(next(reader, None) is None, "Unexpected trailing rows")
    return Series(config, blocks, planes, layers, filtered)


def _fold(planes):
    """Centre the time and plane means separately at each height, then reflect."""
    rows = [
        _central(tuple(map(fmean, zip(*samples, strict=True))))
        for samples in zip(*planes, strict=True)
    ]
    n = len(rows) // 2
    for j in range(n):
        a, b = rows[j], rows[-1 - j]
        b = b._replace(uv=-b.uv)
        yield Sample(*((x + y) / 2 for x, y in zip(a, b, strict=True)))


def _index(seconds, window):
    index = round(seconds / window)
    _clock(index * window, seconds, "window selection")
    return index


def compare(series, dns=None, *, start=0.0, end=None):
    """Compare the selected whole blocks in units of the imposed wall stress."""
    c = series.config
    laminar = c["init"] == "laminar"
    if not laminar:
        _require(dns is not None, "Supply --dns for a perturbed or quiet channel")
        _agree(c["re_tau"], dns.re_tau, "DNS friction Reynolds number")
        if "bulk_target_m_s" in c:
            _agree(c["bulk_target_m_s"], dns.bulk_plus, "DNS bulk target")
    duration = c["window_s"]
    begin = _index(start, duration)
    stop = c["blocks"] if end is None else _index(end, duration)
    _require(0 <= begin < stop <= c["blocks"], "Invalid selected interval")
    blocks = series.blocks[begin:stop]
    profiles = []
    for j, values in enumerate(_fold(series.planes[begin:stop])):
        y = (2 * j + 1) / c["ny"]
        ref = (
            Sample(c["re_tau"] * y * (2 - y) / 2, 0, 0, 0, 0) if laminar else dns.at(y)
        )
        row = dict(y=y, y_plus=y * c["re_tau"], **values._asdict())
        row.update({"ref_" + k: v for k, v in ref._asdict().items()})
        profiles.append(row)
    target_bulk = c["re_tau"] / 3 if laminar else dns.bulk_plus
    bulk = fmean(p["u"] for p in profiles)
    low, high = (fmean(b[k] for b in blocks) for k in ("low_pa", "high_pa"))
    tau = (low + high) / 2
    # Probe the linear wall slope using the first point in each profile.
    # The applied stress sees the predictor after advection. Exported
    # velocities sample accepted states at the two ends of each step.
    first = profiles[0]
    reference_slope_pa = first["ref_u"] / first["y_plus"]
    sampled_slope_pa = first["u"] / first["y_plus"]
    _require(bulk > 0, "Expected positive bulk speed")
    rms = {}
    for key in Sample._fields:
        base = fmean(p["ref_" + key] ** 2 for p in profiles)
        mse = fmean((p[key] - p["ref_" + key]) ** 2 for p in profiles)
        rms[key + "_rms"] = math.sqrt(mse)
        if base > 0:
            rms[key + "_relative_pct"] = 100 * math.sqrt(mse / base)
    energy = {
        key: math.fsum(b[key] for b in blocks)
        for key in (
            "body_j",
            "dissipation_j",
            "explicit_j",
            "advection_loss_j",
            "projection_loss_j",
        )
    }
    summary = dict(
        **c,
        start_s=blocks[0]["start_s"],
        end_s=blocks[-1]["end_s"],
        steps=sum(b["steps"] for b in blocks),
        retries=sum(b["retries"] for b in blocks),
        max_divergence=max(b["divergence_s_inv"] for b in blocks),
        max_impulse_defect_ns=max(b["impulse_defect_ns"] for b in blocks),
        bulk=bulk,
        bulk_ref=target_bulk,
        bulk_bias_pct=100 * (bulk / target_bulk - 1),
        bulk_change=blocks[-1]["bulk_end"] - blocks[0]["bulk_start"],
        low_pa=low,
        high_pa=high,
        wall_pa=tau,
        reference_slope_pa=reference_slope_pa,
        sampled_slope_pa=sampled_slope_pa,
        wall_sampling_gap_pa=tau - sampled_slope_pa,
        drive_pa_m=fmean(b.get("drive_pa_m", 1.0) for b in blocks),
        cf=2 * tau / bulk**2,
        cf_ref=2 / target_bulk**2,
        cf_bias_pct=100 * (tau * (target_bulk / bulk) ** 2 - 1),
        kinetic_change_j=blocks[-1]["after_j"] - blocks[0]["before_j"],
        resolved_tke=fmean((p["uu"] + p["vv"] + p["ww"]) / 2 for p in profiles),
        resolved_uv=fmean(p["uv"] for p in profiles),
        ref_uv=fmean(p["ref_uv"] for p in profiles),
        **rms,
        **energy,
    )
    if "cw" in c:
        summary.update(
            nu_t_mean=fmean(b["nu_t_mean"] for b in blocks),
            nu_t_peak=max(b["nu_t_peak"] for b in blocks),
        )
    return dict(summary=summary, profiles=profiles)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("history", type=Path)
    parser.add_argument("--dns", type=Path)
    parser.add_argument("--start", type=float, default=0.0)
    parser.add_argument("--end", type=float)
    args = parser.parse_args()
    try:
        result = compare(
            read(args.history),
            load(args.dns) if args.dns else None,
            start=args.start,
            end=args.end,
        )
        print(json.dumps(result, indent=2, allow_nan=False))
    except (ValueError, OSError, csv.Error, ArithmeticError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
