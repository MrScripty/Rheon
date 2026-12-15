"""Compare the two cubic-grid plate sweeps against the analytical load.

Input is the combined stdout and stderr from the ignored Rust density
tests. Keep time step fixed when estimating spatial order. The two 64³
runs give a separate comparison in time.
"""

import argparse
import csv
import json
import math
from pathlib import Path
import re


END_S = 0.0125
# Integrate the normal velocity derivative on the planar face. The
# stream function decays at 1/s, so time integration gives 1-exp(-t).
INITIAL_N = 2 * 0.02 * 5 / 0.375 * (0.25 * 256 / 315)**2
FINAL_N = INITIAL_N * math.exp(-END_S)
IMPULSE_NS = INITIAL_N * -math.expm1(-END_S)
GRIDS = {48: (16, 24, 32, 48, 64), 96: (64, 96, 128)}
METRICS = ("impulse_rel", "velocity_l2_rel", "end_rel", "pre_kick_rel")
FIELDS = ("n", "wet", "steps", *METRICS[:2], "depth_m", "wet_average",
          "end_rel", "impulse_ns", "end_n", "momentum_error_ns", "work_error_j",
          "loss_j", "damping_j", "pre_kick_rel", "pre_kick_n")


def source_x(x, height, z):
    """Pointwise acceleration at time zero from u_t - nu Laplacian(u)."""
    def window(coordinate):
        r = 4*coordinate - 2
        b = 1 - r*r
        return b**4, -128*b*b*(1 - 7*r*r)

    a, axx = window(x)
    b, bzz = window(z)
    s = height / 0.375
    u = 10*s*(1-s)**3*(1-3*s)
    uyy = -120*(1-s)*(1-5*s+5*s*s) / 0.375**2
    return -u*a*b - 0.01*(uyy*a*b + u*(axx*b + a*bzz))


def final_increment(n, steps):
    """Predict the force jump on the aligned grid without any solver velocities."""
    h = 1/n
    lo, hi = n//4, 3*n//4
    refined, remaining = [], []
    # Only the top face has an X source. Keep the original one-cell
    # margin in both tangents. A refined link needs two eligible cells.
    for k in range(lo, hi):
        for i in range(lo, hi):
            share = 0.
            base = 0.
            for j in (i, i+1):
                x, z = j*h, (k+0.5)*h
                first = source_x(x, 0.5*h, z)
                second = source_x(x, 1.5*h, z)
                # Two MAC samples each supply half the planar estimate.
                base += (1.5*first - second/6)/h
                if lo+2 <= j <= hi-2 and lo < k < hi-1:
                    # Half a patch at distance h/64 from the wall.
                    refined.append(32*first/h)
                    share += 0.5
            remaining.append((1-share)*base)
    factor = h*h * 0.02 * math.exp(-END_S) * math.expm1(END_S/steps)
    return math.fsum(refined)*factor, math.fsum(remaining)*factor


def measurements(logs):
    """Check the applied impulse, endpoint and diagnostic before the last kick."""
    samples, summaries = {}, {}
    for log in logs:
        if not re.search(r"^test result: ok\. [1-9]\d* passed; 0 failed;", log, re.M):
            raise ValueError("Expected a completed, successful Rust density test")
        for tag, line in re.findall(r"^(?:test \S+ \.\.\. )?(COMPACT|DENSITY) (.+)$", log, re.M):
            cells = next(csv.reader([line]))
            fields = FIELDS if tag == "COMPACT" else ("n", "wet", "steps", *METRICS)
            if len(cells) != len(fields):
                raise ValueError(f"Incomplete {tag} row")
            raw = dict(zip(fields, cells))
            if tag == "COMPACT" and raw.pop("wet_average") != "false":
                raise ValueError("Expected point samples on the aligned grid")
            row = {name: int(x) if name in ("steps", "n") else float(x)
                   for name, x in raw.items()}
            steps, n = key = row["steps"], row["n"]
            if (n not in GRIDS.get(steps, ()) or row["wet"] != 1 or
                    not all(map(math.isfinite, row.values()))):
                raise ValueError(f"Unexpected grid or nonfinite result at {key}")
            target = samples if tag == "COMPACT" else summaries
            if key in target:
                raise ValueError(f"Repeated {tag} measurement at {key}")
            target[key] = row
    for steps, grids in GRIDS.items():
        for n in grids:
            key = steps, n
            if key not in samples or key not in summaries:
                raise ValueError(f"Missing measurement at {key}")
            sample = samples[key]
            if any(sample[m] != summaries[key][m] for m in METRICS):
                raise ValueError(f"Inconsistent summary at {key}")
            if not (sample["depth_m"] == 1/64 and sample["velocity_l2_rel"] >= 0 and
                    0 <= sample["momentum_error_ns"] < 1e-13 and
                    0 <= sample["work_error_j"] < 1e-12 and
                    sample["loss_j"] > 0 and sample["damping_j"] >= 0):
                raise ValueError(f"Invalid depth, velocity or balance at {key}")
            for value, error, ref in (("impulse_ns", "impulse_rel", IMPULSE_NS),
                                      ("end_n", "end_rel", FINAL_N),
                                      ("pre_kick_n", "pre_kick_rel", FINAL_N)):
                if not math.isclose(sample[value] / ref - 1, sample[error], abs_tol=1e-12, rel_tol=1e-12):
                    raise ValueError(f"Incorrect {error} at {key}")
            refined, remaining = final_increment(n, steps)
            error = sample["end_n"] - sample["pre_kick_n"] - refined - remaining
            if abs(error) > 1e-12:
                raise ValueError(f"Incorrect final acceleration response at {key}")
            sample.update(refined_jump_n=refined, remaining_jump_n=remaining, jump_error_n=error)
    return samples


def compare(samples):
    pairs = []
    for steps, grids in GRIDS.items():
        for a, b in zip(grids, grids[1:]):
            coarse, fine = samples[steps, a], samples[steps, b]
            orders = {}
            for metric in METRICS:
                x, y = abs(coarse[metric]), abs(fine[metric])
                orders[metric] = ((math.log(x) - math.log(y)) / math.log(b/a)
                                  if x and y else None)
            pairs.append(dict(steps=steps, coarse=a, fine=b, order=orders))
    return dict(exact_impulse_ns=IMPULSE_NS, exact_end_n=FINAL_N,
                measurements=[samples[key] for key in sorted(samples)],
                spatial=pairs, time_change_at_64={
                    m: samples[96, 64][m] - samples[48, 64][m] for m in METRICS
                })


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("logs", type=Path, nargs="+")
    args = parser.parse_args()
    try:
        data = measurements(path.read_text(encoding="utf-8") for path in args.logs)
        print(json.dumps(compare(data), indent=2, allow_nan=False))
    except (ValueError, OSError, csv.Error) as e:
        parser.error(str(e))


if __name__ == "__main__":
    main()
