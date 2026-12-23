"""Cross-check upward volume flux against saved streamwise velocity profiles.

Run on a completed voxel_graded_backstep --balance directory. This compares
each integer-second profile with the immediately following accepted interval.
The last profile has no successor. Use graded_balance.py for momentum closure.
"""

import argparse
import csv
from itertools import tee
import math
from pathlib import Path
import sys

from graded_balance import BALANCE, BUDGETS, clock, configuration, records, step_rows


PROFILES = "step,time,x,j,y,u,v"
SECTIONS = ((4, 6), (6, 10))


def profile(rows, faces, step, time):
    values = {}
    for x in (1, 4, 6, 10):
        values[x] = []
        for j, (low, high) in enumerate(zip(faces, faces[1:])):
            row = next(rows, None)
            if (
                not row
                or row["step"] != step
                or row["time"] != time
                or row["x"] != x
                or row["j"] != j
                or row["y"] != 0.5 * (low + high)
            ):
                raise ValueError(f"Invalid profile at step {step}, x={x}, j={j}")
            values[x].append(row["u"])
    return values


def flux_errors(rows, u, faces, span, divergence, nz):
    # The two half-weighted U control volumes at the ends turn the
    # primal X fluxes into the same (1/4, 1/2, 1/4) stencil as the
    # profile. Internal fluxes cancel, Z is periodic and the floor is
    # impermeable. The top flux therefore integrates U_left - U_right.
    for (x0, x1, j), row in rows.items():
        section = math.fsum(
            (u[x0][k] - u[x1][k]) * (faces[k + 1] - faces[k]) for k in range(j)
        )
        expected = section / (x1 - x0)
        observed = row["top_volume_m3"] / (row["dt"] * span * (x1 - x0))
        error = abs(observed - expected)
        # The divergence bound is per second. Integrate over the region
        # and divide by its top area. Allow span-mean roundoff at Uref = 1.
        rounding = 8 * nz * math.ulp(max(1.0, abs(expected), abs(observed)))
        if not math.isfinite(error) or error > divergence * faces[j] + rounding:
            raise ValueError(
                f"Top flux mismatch at step {row['step']}, x0={x0}, j={j}"
                f" ({observed} versus {expected} m/s)"
            )
        yield error


def check_flux(directory: Path) -> tuple[int, float]:
    """Return comparison count and largest absolute upward velocity error in m/s."""
    c, faces, rate = configuration(directory)
    if c["samples"] < 2:
        raise ValueError("Flux comparison needs at least two seconds")
    regions = {
        (x0, x1, j): faces[j] for x0, x1 in SECTIONS for j in range(1, c["height"] + 1)
    }
    count, maximum = 0, 0.0
    with (
        (directory / "budgets.csv").open(newline="") as budgets,
        (directory / "profiles.csv").open(newline="") as profiles,
        (directory / "balance.csv").open(newline="") as balance,
    ):
        schedule, diagnostics = tee(records(budgets, BUDGETS))
        steps = clock(schedule, c, rate)
        samples = records(profiles, PROFILES)
        rows = records(balance, BALANCE)
        previous = None
        for (step, time, dt), budget in zip(steps, diagnostics, strict=True):
            block = step_rows(rows, step, time, dt, regions)
            # The discharge stays fixed at the previous projected state
            # throughout advection, including both limited stages. Compare
            # before this step can replace the saved profile.
            if previous is not None:
                velocity, divergence = previous
                errors = flux_errors(
                    block, velocity, faces, c["span_h"], divergence, c["nz"]
                )
                for error in errors:
                    count += 1
                    maximum = max(maximum, error)
                previous = None
            if time.is_integer():
                previous = profile(samples, faces, step, time), budget["div_max"]
        if next(samples, None) is not None or next(rows, None) is not None:
            raise ValueError("Extra profiles or balances after final step")
    return count, maximum


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("run_dir", type=Path)
    args = parser.parse_args(argv)
    try:
        count, maximum = check_flux(args.run_dir)
    except (OSError, ValueError, ArithmeticError, csv.Error) as exc:
        parser.error(str(exc))
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow(["count", "max_abs_error_m_s"])
    writer.writerow([count, maximum])


if __name__ == "__main__":
    main()
