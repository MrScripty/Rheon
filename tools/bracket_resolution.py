"""Compare uniform bracket loads and wall sampling across grids or timesteps.

Supply EDGE=FILE pairs in comparison order. Each --wall-units-csv=NAME.csv
needs its matching NAME.history.csv. Keep geometry, material and forcing fixed.
"""

import argparse
import csv
import math
from pathlib import Path

from compare_bracket_walls import compare, read_history, read_snapshot_with_method


def inlet_speed(history):
    """One square metre of inlet makes volume rate numerically equal to speed."""
    if "transport" not in history:
        return None
    rates = [v / dt for v, dt in zip(history["transport"]["inlet"], history["dt"])]
    if (not math.isfinite(rates[0]) or rates[0] <= 0 or
            any(not math.isclose(v, rates[0]) for v in rates)):
        raise ValueError("Expected a constant positive inlet speed")
    return rates[0]


def check_pair(previous, current, vary_time):
    n, first = previous
    m, second = current
    a, b = inlet_speed(first), inlet_speed(second)
    if (a is None) != (b is None) or (a is not None and not math.isclose(a, b)):
        raise ValueError("Use the same boundary conditions and inlet speed")
    if first["time"][-1] != second["time"][-1]:
        raise ValueError("Run endpoints differ")
    same_clock = first["time"] == second["time"] and first["dt"] == second["dt"]
    if vary_time:
        if n != m or same_clock:
            raise ValueError("A timestep study requires one grid and different schedules")
    elif n == m or not same_clock:
        raise ValueError("A grid study requires different grids and identical accepted schedules")


def change(new, old):
    return "—" if not old else f"{100 * (new / old - 1):+.3f}%"


def study(runs, vary_time=False):
    if len(runs) < 2:
        raise ValueError("Supply at least two uniform runs")
    previous = None
    method = None
    last_impulse = last_shear = None
    lines = []
    for spec in runs:
        n, filename = spec.split("=", 1)
        n, path = int(n), Path(filename)
        if not 8 <= n <= 256:
            raise ValueError("Use edge counts from 8 to 256")
        data, current_method = read_snapshot_with_method(path, n, uniform=True)
        if method is not None and current_method != method:
            raise ValueError("Use the same wall traction method throughout a resolution study")
        method = current_method
        end, patches, units, spacing = data
        if spacing is None or units is None:
            raise ValueError(f"{path} requires complete --wall-units-csv data")
        # Independently verify the clipped area of each bin at this resolution.
        wall = compare(patches, patches, n, units)
        history = read_history(path, end)
        if any(history["expanded"]):
            raise ValueError("Use uniform grids without block growth")
        if previous is not None:
            check_pair(previous, (n, history), vary_time)
        impulse = 1000 * history["impulse"]
        shear = wall["mean"]
        row = (f"| {n}³ | {len(history['dt'])} | {1e3 * max(history['dt']):.6g} "
               f"| {impulse:.6f} | {change(impulse, last_impulse)} "
               f"| {1000 * spacing:.5f} | {shear:.5f} "
               f"| {change(shear, last_shear)} | {wall['innerYMean']:.5f} |")
        lines.append(row)
        del patches, units, wall
        previous = n, history
        last_impulse, last_shear = impulse, shear
    return "\n".join([
        f"Uniform bracket at {end * 1000:.8g} ms. Changes are relative to the preceding row.",
        f"Impulse covers the whole solid. Endpoint means cover the inner face with {method} traction.",
        "",
        "| Grid | Steps | Max dt (ms) | X impulse (mN·s) | Change | Effective distance (mm) "
        "| Shear (mPa) | Change | y+ |",
        "|---|---:|---:|---:|---:|---:|---:|---:|---:|",
        *lines,
    ])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--vary-time", action="store_true", help="compare intervals on one grid")
    parser.add_argument("runs", nargs="+", metavar="EDGE=FILE")
    args = parser.parse_args()
    try:
        print(study(args.runs, args.vary_time))
    except (OSError, KeyError, TypeError, ValueError, csv.Error, OverflowError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
