"""Compare the time sensitivity of split and forced +X bracket loads.

Supply the split coarse and fine runs, then their forced counterparts.
Each run needs the six strip exports including response.csv. Every coarse
interval must contain at least two whole fine steps. Differences are coarse
minus fine impulses divided by the coarse duration, in N. Means and RMS
use the accepted coarse durations. Neither run is an exact reference.
"""

import argparse
import csv
import json
import math
from pathlib import Path

from bracket_depth import grade_settings, read
from bracket_response import OPEN, records
from bracket_startup import same_time


def impulses(folder, clock, strips):
    """Recover the accepted interval loads after the full patch and budget audit."""
    rows = records(folder/"history.csv", (*OPEN, "wall_strips"))
    result = []
    for i, (row, (t, dt)) in enumerate(zip(rows, clock, strict=True), 1):
        if (row["step"], row["time_s"], row["dt_s"], row["wall_strips"]) != (i, t, dt, strips):
            raise ValueError(f"History disagrees with the audited clock or wall strips in {folder}")
        result.append((dt*row["pressure_x_n"], dt*row["viscous_x_n"]))
    return result


def substeps(coarse, fine):
    """Match cumulative endpoints and check the independently recorded durations."""
    begin = 0
    groups = []
    for t, dt in coarse:
        end = begin
        while end < len(fine) and fine[end][0] < t and not same_time(fine[end][0], t):
            end += 1
        if end == len(fine) or not same_time(fine[end][0], t):
            raise ValueError(f"Missing fine endpoint at coarse time {t} s")
        if end == begin:
            raise ValueError(f"Expected multiple fine steps through {t} s")
        group = range(begin, end+1)
        if not same_time(math.fsum(fine[j][1] for j in group), dt):
            raise ValueError(f"Fine durations do not cover the coarse interval through {t} s")
        groups.append(group)
        begin = end+1
    if begin != len(fine):
        raise ValueError("Fine steps extend beyond the coarse clock")
    return groups


def differences(clock, groups, coarse, fine, split):
    deltas = []
    for (_, dt), group, (pressure, shear) in zip(clock, groups, coarse, strict=True):
        dp = math.fsum([pressure, *(-fine[j][0] for j in group)]) / dt
        ds = math.fsum([shear, *(-fine[j][1] for j in group)]) / dt
        deltas.append((dp, ds, dp+ds))

    def window(begin, end):
        steps = range(begin, end)
        duration = math.fsum(clock[i][1] for i in steps)

        def stats(k):
            terms = [(clock[i][1]/duration, deltas[i][k]) for i in steps]
            return dict(mean_n=math.fsum(w*d for w, d in terms),
                        max_abs_n=max(abs(d) for _, d in terms),
                        rms_n=math.hypot(*(math.sqrt(w)*d for w, d in terms)))

        return dict(start_s=clock[begin-1][0] if begin else 0., end_s=clock[end-1][0],
                    coarse_steps=len(steps), fine_steps=sum(len(groups[i]) for i in steps),
                    pressure=stats(0), shear=stats(1), total=stats(2))

    return dict(startup=window(0, split), hold=window(split, len(clock)),
                first_hold=window(split, split+1))


def compare(split_coarse, split_fine, forced_coarse, forced_fine):
    clocks, loads = [], []
    for i, folder in enumerate((split_coarse, split_fine, forced_coarse, forced_fine)):
        model, clock, sites, run = read(folder)
        edge, method, strips, offset, target, ramp = model
        if method.endswith("-forced") != (i >= 2):
            raise ValueError(f"Expected split runs first and forced runs last, check {folder}")
        base = method.removesuffix("-forced")
        depth = run["strip_depth_m"]
        grade = grade_settings(run)
        config = edge, base, strips, offset, target, ramp, depth, grade
        if i == 0:
            reference, ownership = config, sites
        elif config != reference:
            raise ValueError(f"Changed grid, wall method, subdivisions, placement, inlet or depth in {folder}")
        elif sites != ownership:
            raise ValueError(f"Changed patch ownership in {folder}")
        if i >= 2 and clock != clocks[i-2]:
            raise ValueError(f"Split and forced clocks differ in {folder}")
        clocks.append(clock)
        loads.append(impulses(folder, clock, strips))
    coarse, fine = clocks[:2]
    groups = substeps(coarse, fine)
    matches = [i+1 for i, (t, _) in enumerate(coarse[:-1]) if same_time(t, ramp)]
    if len(matches) != 1:
        raise ValueError("Expected one interior ramp endpoint")
    return dict(edge=edge, wall_method=base, wall_strips=strips, strip_depth_m=depth,
                offset_cells=offset, target_m_s=target, ramp_s=ramp, patches=len(ownership),
                difference="coarse_minus_fine", **grade,
                split=differences(coarse, groups, loads[0], loads[1], matches[0]),
                forced=differences(coarse, groups, loads[2], loads[3], matches[0]))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("split_coarse", "split_fine", "forced_coarse", "forced_fine"):
        parser.add_argument(key, type=Path)
    args = parser.parse_args()
    try:
        print(json.dumps(compare(**vars(args)), indent=2, allow_nan=False))
    except (OSError, ValueError, ArithmeticError, csv.Error) as exc:
        parser.error(str(exc))
