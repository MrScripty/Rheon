"""Move the transition from refined to coarse cells for the impulsive plate.

    python3 -B tools/wall_strip_depth.py plate.csv [--csv]

The input is the original Rust sweep. Three refined parent cells must
reproduce its two stresses. Greater depths are independent 1D experiments.
"""

import argparse
import csv
import math
from pathlib import Path
import sys

from wall_strip import IMPULSE_S, analyse, reference


EDGE, SPLIT = 128, 32
WET = (1/64, .16, .88, 1.)
STEPS = (48, 96, 192)
DEPTHS = (3, 4, 6, 8)
RHO, MU = 2., .02


def widths(wet, parents):
    """Partition the same fluid depth, including the wet part of the first cell."""
    if wet not in WET or parents not in DEPTHS:
        raise ValueError("Unsupported wet fraction or depth for the plate sweep")
    first = max(1, math.floor(wet*SPLIT + .5))
    return ([wet/(EDGE*first)] * first +
            [1/(EDGE*SPLIT)] * ((parents-1)*SPLIT) +
            [1/EDGE] * (EDGE//2-parents))


def plate(wet, parents, steps):
    """Advance a unit-speed layer with no forcing and a stationary no-slip wall.

    Solve for acceleration a. With L the strip diffusion matrix, E the
    explicit outer links and M the layer masses, the system is
    (M - θ Δt L) a = (L + E) u. The implicit block includes the first
    unpartitioned cell. All velocities persist individually between steps.
    """
    if steps not in STEPS:
        raise ValueError("Unsupported timestep count for the plate sweep")
    width = widths(wet, parents)
    mass = [RHO*w for w in width]
    # Link i is on the left of cell i. At the wall the distance is w₀/2.
    conductance = [2*MU/(left+right) for left, right in zip([0.] + width, width)]
    last = len(width) - (EDGE//2-parents)
    dt = IMPULSE_S/steps
    # Two initial backward Euler half steps replace one midpoint step.
    # Both schemes have θ Δt = dt/2, allowing one Thomas factorization.
    alpha = dt/2
    lower = [0.] * (last+1)
    pivot = mass.copy()
    for i in range(last+1):
        left = alpha*conductance[i]
        right = alpha*conductance[i+1] if i < last else 0.
        pivot[i] += left+right
        if i:
            lower[i] = left/pivot[i-1]
            pivot[i] -= lower[i]*left

    velocity = [1.] * len(width)
    impulse = 0.
    for stage in range(steps+1):
        duration = alpha if stage < 2 else dt
        # Opposite signs on either side of each link, zero far-end flux.
        flux = [k*(v-u) for k, u, v in zip(conductance, [0.] + velocity, velocity)]
        flux.append(0.)
        a = [right-left for left, right in zip(flux, flux[1:])]
        for i in range(1, last+1):
            a[i] += lower[i]*a[i-1]
        for i in range(last, len(a)):
            a[i] /= pivot[i]
        for i in range(last-1, -1, -1):
            a[i] = a[i]/pivot[i] + lower[i+1]*a[i+1]
        impulse += duration*conductance[0]*(velocity[0] + alpha*a[0])
        velocity = [v + duration*rate for v, rate in zip(velocity, a)]

    deficit = math.fsum(m*(1-v) for m, v in zip(mass, velocity))
    return impulse/IMPULSE_S, conductance[0]*velocity[0], abs(deficit-impulse)


def sweep(path):
    rust = {(r["wet"], r["steps"]): r for r in analyse(path)
            if r["case"] == "impulse" and r["method"] == "strip" and
            r["edge"] == EDGE and r["split"] == SPLIT}
    rows = []
    for wet in WET:
        height = (EDGE//2-1+wet)/EDGE
        exact_mean, exact_end, _ = reference("impulse", height)
        for steps in STEPS:
            measured = rust.get((wet, steps))
            if measured is None:
                raise ValueError(f"Missing Rust impulse row for wet={wet:g}, steps={steps}")
            for parents in DEPTHS:
                mean, end, residual = plate(wet, parents, steps)
                mean_delta = end_delta = None
                if parents == 3:
                    mean_delta = mean - measured["mean_pa"]
                    end_delta = end - measured["endpoint_pa"]
                    if max(abs(mean_delta), abs(end_delta)) > 1e-10:
                        raise ValueError(f"Three-parent result differs from Rust at wet={wet:g}, "
                                         f"steps={steps} by {mean_delta:g}, {end_delta:g} Pa")
                rows.append(dict(edge=EDGE, wet=wet, split=SPLIT, parents=parents,
                                 depth_m=(parents-1+wet)/EDGE, steps=steps, dt_s=IMPULSE_S/steps,
                                 mean_pa=mean, endpoint_pa=end,
                                 exact_mean_pa=exact_mean, exact_endpoint_pa=exact_end,
                                 mean_error=(mean-exact_mean)/exact_mean,
                                 endpoint_error=(end-exact_end)/exact_end,
                                 momentum_error_pa_s=residual,
                                 rust_mean_delta_pa=mean_delta, rust_endpoint_delta_pa=end_delta))
    return rows


def table(rows):
    matched = [r for r in rows if r["parents"] == 3]
    mean_diff = max(abs(r["rust_mean_delta_pa"]) for r in matched)
    end_diff = max(abs(r["rust_endpoint_delta_pa"]) for r in matched)
    residual = max(r["momentum_error_pa_s"] for r in rows)
    lines = ["## Impulsive plate · 128 cells per metre · 32 subdivisions",
             f"Maximum absolute difference from Rust at depth 3 across {len(matched)} cases "
             f"is {mean_diff:.3g} Pa for mean shear and {end_diff:.3g} Pa for endpoint shear. "
             f"Maximum momentum residual is {residual:.3g} Pa·s.",
             "Columns give signed error in percent by refined parent count, including "
             "the first wet cell. Depths above 3 are one-dimensional predictions."]
    for key, title in (("mean", "Mean shear"), ("endpoint", "Endpoint shear")):
        target = rows[0][f"exact_{key}_pa"]
        lines.extend(["", f"### {title} · analytical {target:.8g} Pa", "",
                      "| Wet fraction | Steps | " + " | ".join(map(str, DEPTHS)) + " |",
                      "|" + "---:|" * (len(DEPTHS)+2)])
        for wet in WET:
            for steps in STEPS:
                errors = [100*r[f"{key}_error"] for r in rows
                          if r["wet"] == wet and r["steps"] == steps]
                lines.append(f"| {wet:g} | {steps} | " +
                             " | ".join(f"{e:+.6g}" for e in errors) + " |")
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("input", type=Path, help="Rust wall-strip benchmark CSV")
    parser.add_argument("--csv", action="store_true", help="SI rows with signed fractional errors")
    args = parser.parse_args()
    try:
        rows = sweep(args.input)
        if args.csv:
            writer = csv.DictWriter(sys.stdout, fieldnames=rows[0], lineterminator="\n")
            writer.writeheader()
            writer.writerows(rows)
        else:
            print(table(rows))
    except (ValueError, OSError, csv.Error) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
