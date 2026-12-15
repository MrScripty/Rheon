"""Check and combine one-row voxel_oblique_wave CSVs in input order.

    python3 -B tools/oblique_wave.py [--steps 32] RUN.csv [MORE.csv ...] > combined.csv

The table retains every SI measurement, including signed drift and transfer.
The default is 16 steps. Both schedules end at 1/128 second.
The unit-mass slab has a pressure interface normal to X. Only Y and Z
momentum changes must equal the corresponding transfer impulses.
"""

import argparse
import cmath
import csv
import math
from pathlib import Path
import sys


HEADER = (
    "backend", "n", "mode", "steps", "time_s", "dt_s", "rms_m_s", "max_m_s",
    "before_j", "after_j", "exact_after_j", "drift_x_ns", "drift_y_ns", "drift_z_ns",
    "transfer_x_ns", "transfer_y_ns", "transfer_z_ns", "host_bytes", "device_bytes",
)
MEAN = (.375, .125, .0625)
MODES = ("uniform", "moment", "zero-mean", "damped", "affine", "cubic", "combined", "skew", "cycle", "span", "matched")
SHEAR = (.125, .0625, -.0625)
WAVE = (2, -1, 3)
END_S = 1/128
STEPS = 16
ROUND_OFF_NS = 1e-13


def energy_j(n, mode, time_s):
    """Energy of exact MAC averages in the periodic unit cube at unit density."""
    decay = math.exp(-math.tau**2*sum(k*k for k in WAVE)*time_s/256)
    levels = (n,) if mode == "uniform" else (n, n//2)
    energy = .5*math.fsum(u*u for u in MEAN)
    for edge in levels:
        # Integrate exp(i*theta) over each tangential face interval.
        # Every complete Y row has zero wave mean and mean square 1/2.
        # Each level of a two-level slab occupies half the volume.
        phases = [1j*math.tau*k/edge for k in WAVE]
        averages = [abs((cmath.exp(p)-1)/p) for p in phases]
        for d, b in enumerate(SHEAR):
            amplitude = b*decay*math.prod(a for t, a in enumerate(averages) if t != d)
            energy += amplitude**2/(4*len(levels))
    return energy


def check(row, steps):
    n, mode = row["n"], row["mode"]
    if n not in (16, 32, 64, 128) or mode not in MODES:
        raise ValueError("Unexpected wave grid or mode")
    if row["backend"] not in ("cpu-mg", "cuda-mg"):
        raise ValueError("Unknown wave backend")
    if row["host_bytes"] <= 0 or (row["device_bytes"] > 0) != (row["backend"] == "cuda-mg"):
        raise ValueError("Inconsistent host or device byte count")
    if steps not in (16, 32) or (row["steps"], row["dt_s"], row["time_s"]) != (steps, END_S/steps, END_S):
        raise ValueError("Incorrect wave clock")
    for name, time in (("before_j", 0.), ("exact_after_j", row["time_s"])):
        if abs(row[name]-energy_j(n, mode, time)) > 2e-14:
            raise ValueError(f"Incorrect sampled {name}")

    # RMS uses the vector error, maximum uses individual components.
    # The means and kinetic norms must be compatible with that same error.
    rms = row["rms_m_s"]
    if not 0 <= rms <= math.sqrt(3)*row["max_m_s"]:
        raise ValueError("Inconsistent RMS and maximum component error")
    drift = [row[f"drift_{a}_ns"] for a in "xyz"]
    if math.hypot(*drift) > rms + ROUND_OFF_NS:
        raise ValueError("Momentum drift exceeds the RMS bound")
    if row["after_j"] < 0 or abs(math.sqrt(row["after_j"])-math.sqrt(row["exact_after_j"])) > (
            rms/math.sqrt(2) + 2e-14):
        raise ValueError("Kinetic energy violates the RMS bound")

    if row["transfer_x_ns"] != 0.:
        raise ValueError("Unexpected normal transfer")
    for axis in "yz":
        transfer = row[f"transfer_{axis}_ns"]
        if mode != "moment" and abs(transfer) > ROUND_OFF_NS:
            raise ValueError(f"Unexpected {mode} transfer in {axis}")
        if abs(row[f"drift_{axis}_ns"]-transfer) > ROUND_OFF_NS:
            raise ValueError(f"Inconsistent transverse momentum in {axis}")


def load(path, *, steps=STEPS) -> dict:
    """Return the original 19 fields after checking one complete simulation."""
    with Path(path).open(encoding="utf-8", newline="") as stream:
        reader = csv.reader(stream, strict=True)
        try:
            if tuple(next(reader, ())) != HEADER:
                raise ValueError("Expected the oblique wave CSV header")
            cells = next(reader, ())
            if len(cells) != len(HEADER) or next(reader, None) is not None:
                raise ValueError("Expected one complete wave row")
            row = dict(zip(HEADER, cells, strict=True))
            for key, value in row.items():
                if key in ("backend", "mode"):
                    continue
                if not value.isascii() or value.strip() != value or "_" in value:
                    raise ValueError(f"Malformed {key}")
                if key in ("n", "steps", "host_bytes", "device_bytes"):
                    if not value.isdigit():
                        raise ValueError(f"Expected a nonnegative integer for {key}")
                    row[key] = int(value)
                else:
                    row[key] = float(value)
                    if not math.isfinite(row[key]):
                        raise ValueError(f"Nonfinite {key}")
            check(row, steps)
            return row
        except (ValueError, ArithmeticError, csv.Error) as error:
            raise ValueError(f"{path} line {reader.line_num} — {error}") from error


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--steps", type=int, choices=(16, 32), default=STEPS)
    parser.add_argument("inputs", type=Path, nargs="+")
    args = parser.parse_args()
    try:
        rows = [load(path, steps=args.steps) for path in args.inputs]
    except (OSError, ValueError) as error:
        parser.error(str(error))
    writer = csv.DictWriter(sys.stdout, HEADER, lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)


if __name__ == "__main__":
    main()
