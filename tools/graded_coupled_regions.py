"""Compare X momentum budgets from matched --growth --regions histories.

Each region extends from the floor to an actual Y face. Contributions
are signed into the fluid, divided by the top area and elapsed time in
seconds. The pressure terms use modified pressure. Positive top_v_m_s
means upward flow. The centered advection estimate is a diagnostic.
All delta_ columns give coupled QCR2000 minus linear.
"""

import argparse
import csv
from hashlib import sha256
from itertools import pairwise, tee
import math
from pathlib import Path
import struct
import sys

from backstep_growth import STATIONS
import graded_backstep_compare as graded
import graded_balance as balance
from graded_balance_flux import flux_errors
import graded_coupled_compare as study
from graded_growth_compare import profiles
from graded_wake_sections import ADDITIVE

PARTS = tuple(pairwise(STATIONS[1:]))
WHOLE = (STATIONS[1], STATIONS[-1])
SEGMENTS = (*PARTS, WHOLE)
COLUMNS = balance.BALANCE.split(",")
COMMON = (
    "start_s",
    "end_s",
    "first_step",
    "last_step",
    "steps",
    "x0",
    "x1",
    "j",
    "y",
    "area_m2",
)
TERMS = (
    "advective_pa",
    "pressure_pa",
    "normal_pa",
    "top_advection_pa",
    "top_molecular_pa",
    "top_modeled_pa",
    "wall_pa",
    "storage_pa",
    "residual_pa",
    "top_centered_pa",
    "top_v_m_s",
)


def tops(faces):
    interior = range(1, len(faces) - 1)
    return sorted(
        {
            min(interior, key=lambda j: abs(faces[j] - target))
            for target in (0.4, 0.5, 1.0, 1.5)
        }
    )


def read_step(rows, clock, regions):
    """Require the same ordered faces and independent balance on each region."""
    block = {}
    for key, y in regions.items():
        raw = graded.record(rows, balance.BALANCE)
        values = graded.numbers(raw)
        if (int(raw[0]), *values[1:3]) != clock or (
            values[3],
            values[4],
            int(raw[5]),
            values[6],
        ) != (*key, y):
            raise ValueError(
                f"Incorrect region or clock at step {clock[0]}, region {key}"
            )
        row = dict(zip(COLUMNS, values, strict=True))
        block[key] = row
    return block


def partition(block, levels, step):
    for j in levels:
        pieces = [block[a, b, j] for a, b in PARTS]
        whole = block[WHOLE + (j,)]
        for term in balance.END_TERMS:
            left, right = f"left_{term}_ns", f"right_{term}_ns"
            if (
                whole[left] != pieces[0][left]
                or whole[right] != pieces[-1][right]
                or any(a[right] != -b[left] for a, b in pairwise(pieces))
            ):
                raise ValueError(f"Unbalanced shared {term} at step {step}, j={j}")
        for name in ADDITIVE:
            vals = [row[name] for row in pieces]
            if abs(math.fsum(vals) - whole[name]) > 32 * math.ulp(
                math.fsum(map(abs, vals))
            ):
                raise ValueError(f"Nonadditive {name} at step {step}, j={j}")
        for a, b in SEGMENTS:
            if block[a, b, j]["wall_ns"] != block[a, b, levels[0]]["wall_ns"]:
                raise ValueError(f"Wall impulse depends on height at step {step}")


def check_floor(block, level, walls, case, clock):
    # The wall table reconstructs velocity before pressure correction
    # and reports the opposite traction, acting on the solid. Panel
    # averages include half of each endpoint face, as in XRegion.
    step, time, dt = clock
    shear = graded.wall_snapshot(walls, case, step, time)["shear_low"]
    for a, b in SEGMENTS:
        lo, hi = (int((x + 4) * case.x_per_h) for x in (a, b))
        panels = shear[lo:hi]
        factor = dt * case.span_h / case.x_per_h
        expected = -factor * math.fsum(panels)
        observed = block[a, b, level]["wall_ns"]
        # Account for cancellation near reattachment. The reference
        # pressure scale rho Uref² is 1 Pa in this experiment.
        scale = max(1.0, max(map(abs, panels)))
        if abs(observed - expected) > 64 * math.ulp(scale) * len(panels) * factor:
            raise ValueError(f"Floor shear mismatch at step {step}, x/H={a}–{b}")


def history(directory, expected_digest, window):
    mesh, faces, rate = balance.configuration(directory)
    if mesh["x_per_h"] % 2 or window <= 0 or mesh["samples"] % window:
        raise ValueError("Need aligned stations and complete windows")
    levels = tops(faces)
    case = graded.Case(directory=directory, **mesh)
    regions = {(a, b, j): faces[j] for a, b in SEGMENTS for j in levels}
    span = mesh["span_h"]
    centres = [(a + b) * 0.5 for a, b in pairwise(faces)]
    with (directory / "inlet.csv").open(newline="") as inlet:
        u = [r["u"] for r in balance.records(inlet, balance.INLET)]
    # The startup curl changes V and W only. The axial mode has unit
    # span mean. A top above the lip includes nonzero initial momentum.
    initial = {
        j: span * math.fsum(u[i] * (faces[i + 1] - faces[i]) for i in range(j))
        for j in levels
    }
    previous = {(a, b, j): (b - a) * initial[j] for a, b, j in regions}
    digest = sha256()
    results = []
    first, start = 1, 0
    totals = {}
    saved = None
    with (
        (directory / "growth_regions.csv").open(newline="") as stream,
        (directory / "budgets.csv").open(newline="") as budgets,
        (directory / "growth_profiles.csv").open(newline="") as velocity,
        (directory / "walls.csv").open(newline="") as panels,
    ):
        rows = graded.table(stream, balance.BALANCE)
        snapshots = graded.table(velocity, graded.PROFILES)
        walls = graded.table(panels, graded.WALLS)
        schedule, diagnostics = tee(balance.records(budgets, balance.BUDGETS))
        for clock, budget in zip(
            balance.clock(schedule, mesh, rate), diagnostics, strict=True
        ):
            digest.update(struct.pack(">Qdd", *clock))
            step, time, _ = clock
            if not totals:
                totals = {key: balance.Window() for key in regions}
            block = read_step(rows, clock, regions)
            partition(block, levels, step)
            for key, row in block.items():
                if row["before_ns"] != previous[key] and not (
                    step == 1
                    and math.isclose(row["before_ns"], previous[key], rel_tol=1e-13)
                ):
                    raise ValueError(
                        f"Discontinuous storage at step {step}, region {key}"
                    )
                previous[key] = row["after_ns"]
                totals[key].add(row)
            # Volume flux uses the previous state, so check each snapshot
            # against the immediately following interval.
            if saved is not None:
                speeds, divergence = saved
                for _ in flux_errors(
                    block, speeds, faces, span, divergence, mesh["nz"]
                ):
                    pass
                saved = None
            if time.is_integer():
                check_floor(block, levels[0], walls, case, clock)
                speeds = {
                    x: profiles(
                        snapshots,
                        step,
                        time,
                        x,
                        centres,
                        mesh["height"] if x == 0 else 0,
                    )[0]
                    for x in STATIONS
                }
                saved = speeds, budget["div_max"]
            if time == start + window:
                for key, item in totals.items():
                    results.append(
                        item.result(key, regions[key], span, start, time, first, step)
                    )
                totals.clear()
                first, start = step + 1, time
        if any(next(stream, None) is not None for stream in (rows, snapshots, walls)):
            raise ValueError("Extra regional data, velocity or wall samples")
    if digest.hexdigest() != expected_digest:
        raise ValueError("Regional budget clock differs from the paired profiles")
    return results


def compare(ref, linear, coupled) -> list[dict]:
    linear, coupled = Path(linear), Path(coupled)
    # Check the pinned inlet, mode, geometry, clocks, coupled energy and
    # actual shear histories before accepting a paired result.
    summaries, _, _ = study.compare(Path(ref), linear, coupled)
    return from_checked_pair(linear, coupled, summaries[0])


def from_checked_pair(linear, coupled, first):
    """Pair regions after validating both runs against the pinned profile and clock."""
    common = {
        k: first[k] for k in ("case", "mode", "x_per_h", "height", "nz", "clock_sha256")
    }
    left, right = (
        history(d, first["clock_sha256"], study.WINDOW) for d in (linear, coupled)
    )
    result = []
    for a, b in zip(left, right, strict=True):
        if any(a[k] != b[k] for k in COMMON):
            raise ValueError("Inconsistent region, geometry or window")
        row = dict(common, **{k: a[k] for k in COMMON})
        for prefix, source in [("linear", a), ("qcr2000", b)]:
            for name in (*TERMS, "max_abs_residual_ns"):
                row[f"{prefix}_{name}"] = source[name]
        for name in TERMS:
            delta = b[name] - a[name]
            if not math.isfinite(delta):
                raise ValueError("Nonfinite regional difference")
            row[f"delta_{name}"] = delta
        result.append(row)
    return result


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("reference", type=Path)
    parser.add_argument("linear", type=Path)
    parser.add_argument("coupled", type=Path)
    args = parser.parse_args(argv)
    try:
        rows = compare(args.reference, args.linear, args.coupled)
    except (ValueError, ArithmeticError, OSError, csv.Error) as exc:
        parser.error(str(exc))
    out = csv.DictWriter(sys.stdout, fieldnames=rows[0].keys(), lineterminator="\n")
    out.writeheader()
    out.writerows(rows)


if __name__ == "__main__":
    main()
