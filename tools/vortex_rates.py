"""Check first-step Taylor–Green acceleration errors and summarize by component.

    python3 -B tools/vortex_rates.py RUN.csv [MORE.csv ...] > summary.csv

Each file represents one run. RMS and peak component errors are in m/s².
The av, ap and vp columns are signed mean products in m²/s⁴. The all row
sums across vector components before taking square roots. The near bands
extend 2/n metres to either side of X = 0.25 and 0.75 m on every grid.
"""

import argparse
import csv
import math
from pathlib import Path
import sys


RUN = ("backend", "n", "steps", "mode", "passes", "speed_m_s", "dt_s")
MODES = ("uniform", "slope", "split", "moment", "zero-mean",
         "damped", "affine", "cubic", "combined", "skew", "cycle", "span", "matched")
RMS = ("advection", "viscosity", "pressure", "total")
CROSS = ("av", "ap", "vp")
METRICS = (*RMS, *CROSS, "peak")
HEADER = (*RUN, "x_m", "dx_m", "axis", *METRICS)
SUMMARY = (*RUN, "axis", *METRICS, "near_fraction", "near_total", "far_total")


def parse(cells):
    if len(cells) != len(HEADER):
        raise ValueError("Expected a complete acceleration row")
    row = dict(zip(HEADER, cells, strict=True))
    if row["backend"] not in ("cpu-mg", "cuda-mg") or row["mode"] not in MODES:
        raise ValueError("Unknown backend or mode")
    if row["axis"] not in ("x", "y", "z"):
        raise ValueError("Unknown acceleration axis")
    for key, value in row.items():
        if key in ("backend", "mode", "axis"):
            continue
        if not value.isascii() or value.strip() != value or "_" in value:
            raise ValueError(f"Malformed {key}")
        if key in ("n", "steps", "passes"):
            if not value.isdigit():
                raise ValueError(f"Expected a nonnegative integer for {key}")
            row[key] = int(value)
        else:
            row[key] = float(value)
            if not math.isfinite(row[key]):
                raise ValueError(f"Nonfinite {key}")
    if row["n"] not in range(16, 257, 8) or not 1 <= row["steps"] <= 4096:
        raise ValueError("Invalid vortex grid or step count")
    allowed = (0,) if row["mode"] == "uniform" else range(1, 33)
    if row["passes"] not in allowed or row["speed_m_s"] not in (-.25, 0., .25):
        raise ValueError("Invalid pass count or translation speed")
    if not math.isclose(row["dt_s"], .0625/row["steps"], rel_tol=1e-14):
        raise ValueError("Incorrect nominal timestep")
    if not 0 < row["x_m"] < 1 or not 0 < row["dx_m"] < 1:
        raise ValueError("Plane outside the unit interval")
    return row


def check_moments(row):
    a, v, p, total = (row[k] for k in RMS)
    peak = row["peak"]
    if min(a, v, p, total, peak) < 0:
        raise ValueError("Negative acceleration norm")
    fine = row["mode"] == "uniform" or .25 < row["x_m"] < .75
    samples = (16 if fine else 4)*row["n"]  # Two sides per YZ cell.
    if total > peak*(1+2e-12) or peak > total*math.sqrt(samples)*(1+2e-12):
        raise ValueError("Inconsistent total RMS and peak")

    # The correlations are a normalized Gram matrix. Its principal
    # minors must be nonnegative, even for three-way cancellation.
    # Floor the diagonal scales below roundoff in the initial rates.
    x, y, z = (max(r, 1e-14) for r in (a, v, p))
    av, ap, vp = row["av"]/x/y, row["ap"]/x/z, row["vp"]/y/z
    if max(abs(av), abs(ap), abs(vp)) > 1+5e-12:
        raise ValueError("Cross moment exceeds Cauchy bound")
    if 1 + 2*av*ap*vp - av*av - ap*ap - vp*vp < -2e-11:
        raise ValueError("Inconsistent three-stage cross moments")

    # The endpoint derivative is measured separately. Scale roundoff
    # by all three stages, including when their sum nearly vanishes.
    squares = math.fsum((a**2, v**2, p**2))
    residual = math.fsum((squares, -total**2, *(2*row[k] for k in CROSS)))
    if abs(residual) > 1e-11*squares + 2e-14*math.sqrt(squares) + 1e-28:
        raise ValueError("Acceleration variance does not close")


def planes(n, mode):
    """Build the nonoverlapping tiling in integer fine-cell coordinates."""
    i = 0
    while i < n:
        width = 1 if mode == "uniform" or n//4 <= i < 3*n//4 else 2
        for axis in "xyz":
            yield (i+width/2)/n, width/n, axis
        i += width


def load(path) -> list[dict]:
    """Return the checked rows in physical X order, then component order."""
    rows = []
    with Path(path).open(encoding="utf-8", newline="") as stream:
        reader = csv.reader(stream, strict=True)
        try:
            if tuple(next(reader, ())) != HEADER:
                raise ValueError("Expected the vortex rates CSV header")
            for cells in reader:
                row = parse(cells)
                if rows and any(row[k] != rows[0][k] for k in RUN):
                    raise ValueError("Changed run controls")
                check_moments(row)
                rows.append(row)
                if len(rows) > 3*row["n"]:
                    raise ValueError("Excess acceleration rows")
        except (ValueError, ArithmeticError, csv.Error) as error:
            raise ValueError(f"{path} line {reader.line_num} — {error}") from error
    if not rows:
        raise ValueError(f"{path} — Empty vortex rates history")
    n = rows[0]["n"]
    expected = list(planes(n, rows[0]["mode"]))
    if len(rows) != len(expected):
        raise ValueError(f"{path} — Incorrect acceleration row count")
    # The parent and child can form the same coordinate by different
    # arithmetic. Match to half-cell indices, then verify the SI values.
    rows.sort(key=lambda r: (round(2*n*r["x_m"]), r["axis"]))
    for r, (x, dx, axis) in zip(rows, expected, strict=True):
        if r["axis"] != axis or abs(r["x_m"]-x) > 1e-14 or abs(r["dx_m"]-dx) > 1e-14:
            raise ValueError(f"{path} — Expected {axis} plane at {x} m with width {dx} m")
    return rows


def summarize(rows) -> list[dict]:
    """Combine checked plane means. The YZ cross section cancels in volume ratios."""
    n = rows[0]["n"]
    near_width = 8/n
    summaries = []
    for axis in ("x", "y", "z", "all"):
        group = [r for r in rows if axis == "all" or r["axis"] == axis]
        result = {k: rows[0][k] for k in RUN}
        result["axis"] = axis
        for key in RMS:
            result[key] = math.sqrt(math.fsum(r["dx_m"]*r[key]**2 for r in group))
        for key in CROSS:
            result[key] = math.fsum(r["dx_m"]*r[key] for r in group)
        result["peak"] = max(r["peak"] for r in group)
        # Sum the two bands separately to retain a small far-field error.
        near, far = [], []
        for r in group:
            distance = min(abs(r["x_m"]-.25), abs(r["x_m"]-.75))
            part = near if distance < 2/n else far
            part.append(r["dx_m"]*r["total"]**2)
        inside, outside = math.fsum(near), math.fsum(far)
        result["near_fraction"] = inside/(inside+outside) if inside+outside else 0.
        result["near_total"] = math.sqrt(inside/near_width)
        result["far_total"] = math.sqrt(outside/(1-near_width))
        summaries.append(result)
    return summaries


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("inputs", type=Path, nargs="+")
    args = parser.parse_args()
    try:
        reports = [s for path in args.inputs for s in summarize(load(path))]
    except (OSError, ValueError, ArithmeticError) as error:
        parser.error(str(error))
    writer = csv.DictWriter(sys.stdout, SUMMARY, lineterminator="\n")
    writer.writeheader()
    writer.writerows(reports)


if __name__ == "__main__":
    main()
