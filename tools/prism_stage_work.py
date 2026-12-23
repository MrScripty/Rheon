"""Validate voxel_cut_prism --work against its matching force history.

Usage: python3 -B tools/prism_stage_work.py WORK.csv HISTORY.csv

Power is the window mean of the dissipation evaluated at the viscous stage.
It differs from applying a quadratic form to window-mean endpoint velocities.
"""

import argparse
import csv
import json
import math
from pathlib import Path
from statistics import fmean

import numpy as np

import cut_prism_history
import prism_corner_work
import prism_flux


_WINDOWS = ("ramp", "hold")
_HEADER = (
    "shape,n,shift_x_cells,steps,scheme,patch,i,j,k,x_m,y_m,z_m,sx_m2,sy_m2,sz_m2,"
    "ramp_pa,ramp_tx_pa,ramp_ty_pa,ramp_tz_pa,ramp_w,"
    "hold_pa,hold_tx_pa,hold_ty_pa,hold_tz_pa,hold_w"
).split(",")


def _check(a, b, what):
    if not np.allclose(a, b, atol=2e-11, rtol=2e-11):
        raise ValueError("Inconsistent " + what)


def _read(path, run):
    """Each transverse rectangle repeats once per layer in geometry order."""
    rows = []
    with Path(path).open(encoding="utf-8", newline="") as stream:
        reader = csv.reader(stream, strict=True)
        if next(reader, None) != _HEADER:
            raise ValueError("Unexpected work header")
        for k, row in enumerate(reader):
            # Each edge crosses at most ceil(N/4) X and Y planes each.
            if k >= 4 * (2 * run["n"] + 8) or len(row) != len(_HEADER):
                raise ValueError("Invalid work table size")
            if (
                row[0] != run["shape"]
                or row[1] != str(run["n"])
                or float(row[2]) != run["shift_x_cells"]
                or row[3] != str(run["steps"])
                or row[4] != run["scheme"]
            ):
                raise ValueError("Work settings differ from history")
            if row[5] != str(k) or row[8] != str(k % 4):
                raise ValueError("Unexpected patch or layer index")
            rows.append(row[6:])
    if not rows or len(rows) % 4:
        raise ValueError("Incomplete periodic prism")
    data = np.array(rows, float).reshape(-1, 4, len(rows[0]))
    if not np.isfinite(data).all():
        raise ValueError("Nonfinite work input")
    if np.any(data[:, :, 5] != (np.arange(4) + 0.5) / 4) or np.any(data[:, :, 8] != 0):
        raise ValueError("Invalid span geometry")
    geometry = data[:, :, [0, 1, 3, 4, 6, 7]]
    if np.any(geometry != geometry[:, :1]):
        raise ValueError("Geometry changed across layers")
    p = geometry[:, 0].copy()
    p[:, 4:6] *= 4
    return p, data[:, :, 9:].reshape(-1, 4, 2, 5)


def _arc(shape, n, center, p):
    """Map the reflected upper and lower sides into eight 1/16 m bands."""
    i, j, x, y, sx, sy = p.T
    a = np.hypot(sx, sy)
    if (
        np.any(a <= 0)
        or np.any(p[:, :2] % 1 != 0)
        or np.any(np.abs(n * x - i - 0.5) + n * abs(sy) / 2 > 0.5 + 1e-11)
        or np.any(np.abs(n * y - j - 0.5) + n * abs(sx) / 2 > 0.5 + 1e-11)
    ):
        raise ValueError("Invalid patch or containing cell")
    dx, dy = x - center, y - 0.5
    if np.any((sx * dx < 0) | (sy * dy < 0)):
        raise ValueError("Reversed normal")
    if shape == "diamond":
        _check(abs(sx), abs(sy), "slope")
        _check(abs(dx) + abs(dy), prism_flux._R, "inclined wall")
        arc = 0.25 + math.sqrt(2) * dx
    else:
        if np.any(sx * sy != 0):
            raise ValueError("Oblique patch on square")
        _check(np.where(sx != 0, abs(dx), abs(dy)), 0.125, "square wall")
        arc = np.where(sx == 0, 0.375 + dx, np.where(sx < 0, abs(dy), 0.25 - abs(dy)))
    # Each individual side must cover its own 0.25 m without overlap.
    signs = np.sign(p[:, 4:6])
    sides = np.unique(signs, axis=0)
    if len(sides) != 4 or len(np.unique(np.column_stack((i, j, signs)), axis=0)) != len(
        p
    ):
        raise ValueError("Missing side or duplicate patch")
    for side in sides:
        mask = np.all(signs == side, axis=1)
        if shape == "diamond":
            t = math.sqrt(2) * abs(dx[mask])
        else:
            t = 0.125 + (dy if side[0] else dx)[mask]
        lo, hi = np.sort(t - a[mask] / 2), np.sort(t + a[mask] / 2)
        _check(np.r_[lo, 0.25], np.r_[0.0, hi], "side coverage")
    return arc, a


def _classes(shape, n, center, p):
    """Classify wall cells across open links and recover trial leg distances."""
    i, j = p[:, :2].astype(int).T
    ax, ay = (prism_flux._segments(shape, n, center, axis)[-1] for axis in (0, 1))
    sx, sy = p[:, 4:6].T
    code = (4 + 3 * np.sign(sx) + np.sign(sy)).astype(int)
    bits = np.zeros_like(ax, int)
    np.bitwise_or.at(bits, (j, i), 1 << code)
    adjacent = np.zeros_like(ax, bool)
    for axis, (normal, aperture) in enumerate(((sx, ax), (sy, ay))):
        area = np.zeros_like(aperture)
        np.add.at(area, (j, i), n * normal)
        _check(area, np.diff(aperture, axis=1 - axis, append=1), "aperture closure")
        high = np.nonzero(aperture)
        low = np.maximum(0, high[0] - axis), np.maximum(0, high[1] - (1 - axis))
        a, b = bits[low], bits[high]
        changed = (a != 0) & (b != 0) & (a != b)
        adjacent[low] |= changed
        adjacent[high] |= changed
    mixed = (bits[j, i] & (bits[j, i] - 1)) != 0
    classes = dict(
        mixed=mixed, adjacent=~mixed & adjacent[j, i], single=~mixed & ~adjacent[j, i]
    )
    # Integrate the affine X coordinate over the boundary of each wet
    # cell. The work record carries patch geometry but no cell volumes.
    wet = 0.5 * (ax + np.roll(ax, -1, axis=1))
    np.add.at(wet, (j, i), -(n * p[:, 2] - i - 0.5) * n * sx)
    eligible = ~mixed & (shape == "diamond")
    use, triangle, _, distances, _ = prism_corner_work._legs(
        n, p, wet, ax, ay, eligible, eligible
    )
    distance = np.zeros(len(p))
    distance[use] = distances
    small = np.zeros(len(p), bool)
    small[use] = triangle
    return classes, {"triangle": small, "corner": use & ~small}, distance


def _overlap(arc, area, start, end):
    lo = np.maximum(arc - area / 2, start)
    hi = np.minimum(arc + area / 2, end)
    return np.clip((hi - lo) / area, 0, 1)


def _windows(shape, n, arc, area, classes, legs):
    regions = {"all": np.ones(len(arc))}
    for key, radius in (("two", 2 / n), ("fixed", 1 / 16)):
        if shape == "diamond":
            regions[key] = _overlap(arc, area, 0.25 - radius, 0.25 + radius)
        else:
            # Around all four corners on the aligned control.
            r = min(radius, 0.125)
            regions[key] = (
                _overlap(arc, area, 0.125 - r, 0.125 + r)
                + _overlap(arc, area, 0.25, 0.25 + r)
                + _overlap(arc, area, 0.5 - r, 0.5)
            )
    for region, weight in regions.items():
        yield region, weight
        for name, mask in classes.items():
            yield region + "_" + name, weight * mask
        for name, mask in legs.items():
            suffix = dict(all="all", two="outer2", fixed="outer16")[region]
            yield name + "_" + suffix, weight * mask


def _window(data, block, p, area, bands, groups, distance):
    pa, tx, ty, tz, power = data.transpose(2, 0, 1)
    if np.any(power < 0):
        raise ValueError("Negative wall dissipation")
    _check(data, data[:, :1], "periodic means")
    sx, sy = p[:, 4:6].T
    _check(
        (tx * sx[:, None] + ty * sy[:, None]) / area[:, None],
        0,
        "normal component of shear",
    )
    _check(tz, 0, "span shear")
    # For an active rank-one row the square of its mean transverse
    # traction cannot exceed its mean square. Use the actual layer area.
    lower = (distance * area / (4 * prism_corner_work._MU))[:, None] * (tx**2 + ty**2)
    if np.any(lower > power + 1e-13 + 1e-9 * power):
        raise ValueError("Insufficient power for mean wall shear")
    pressure = -sx * pa.mean(axis=1)
    shear = area * tx.mean(axis=1)
    power = power.sum(axis=1)
    for name, values in (("pressure", pressure), ("shear", shear)):
        _check(values.sum(), fmean(r[name + "_n"] for r in block), name)
        expected = [fmean(r[f"{name[0]}{k}_n"] for r in block) for k in range(8)]
        _check(bands @ values, expected, name + " bands")
    result = {}
    for name, weight in groups.items():
        count = int((weight > 0).sum())
        row = dict(
            patches=count,
            layer_patches=4 * count,
            area_m2=float(weight @ area),
            pressure_n=float(weight @ pressure),
            shear_n=float(weight @ shear),
            shear_w=float(weight @ power),
        )
        if not all(map(math.isfinite, row.values())):
            raise ValueError("Nonfinite work integral")
        result[name] = row
    return result


def compare(work_path, history_path):
    """Return full-span stage means in Pa m² (N), W and m² for each window.

    The forces are signed along X on the solid. Count each transverse patch
    once after summing the four layers. Split partial patches by arclength
    in the fixed 1/16 m and two-cell disks around the outer Y tips (all
    four vertices on the aligned control). The leg subsets report actual
    treatment on those footprints for every run. The minimum shear power
    bound applies only where the aperture rule is active. Per-step checks
    against total viscous work are performed by the Rust driver.
    """
    history = cut_prism_history.production(history_path)
    run = history[0]
    n, shape = run["n"], run["shape"]
    center = 0.75 + run["shift_x_cells"] / n
    p, data = _read(work_path, run)
    arc, area = _arc(shape, n, center, p)
    classes, legs, distance = _classes(shape, n, center, p)
    groups = dict(_windows(shape, n, arc, area, classes, legs))
    bands = np.array([_overlap(arc, area, k / 16, (k + 1) / 16) for k in range(8)])
    _check(bands @ area, 0.125, "band areas")
    rule = run["scheme"].partition("-")[2]
    if rule not in ("wedge", "corner"):
        distance[legs["corner"]] = 0
    if rule not in ("wedge", "corner", "aperture"):
        distance[:] = 0
    middle = len(history) // 2
    return {
        name: _window(
            data[:, :, k],
            history[k * middle : (k + 1) * middle],
            p,
            area,
            bands,
            groups,
            distance,
        )
        for k, name in enumerate(_WINDOWS)
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("work", type=Path)
    parser.add_argument("history", type=Path)
    args = parser.parse_args()
    try:
        print(json.dumps(compare(args.work, args.history), indent=2, allow_nan=False))
    except (ValueError, OSError, csv.Error, ArithmeticError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
