"""Time-resolved 3D reference loads on the plane-fitted Rheon bracket.

Run e.g. python3 tools/bracket_fitted_reference.py 6 2 48
for six cells per graded band, first width 2 mm, and 48 intervals.
The module uses no force, pressure or velocity from the voxel solver.
"""

import argparse
import json
import math
from pathlib import Path

import numpy as np
from scipy.optimize import brentq

from bracket_fitted_flow import Flow
from bracket_inertia import PLANES, VOLUME


def _layer(span, count, first):
    """Geometric progression from the solid plane to the end of this band."""
    powers = np.arange(count)
    upper = max(16.0, (span / first) ** (1 / (count - 1)))
    ratio = brentq(lambda r: first * np.sum(r**powers) - span, 1.0, upper)
    return np.r_[0.0, np.cumsum(first * ratio**powers)[:-1], span]


def grid(count, first):
    if (
        type(count) is not int
        or not 3 <= count <= 24
        or not (0.0001 <= first < 0.105 / count)
    ):
        raise ValueError(
            "Expected 3 to 24 cells per band and a positive first width smaller than the band average"
        )

    def axis(planes):
        pieces = []
        for i, (lo, hi) in enumerate(zip(planes, planes[1:])):
            a, b = lo / 100, hi / 100
            if i == 0:
                parts = b - _layer(b - a, count, first)[::-1]
            elif i == len(planes) - 2:
                parts = a + _layer(b - a, count, first)
            else:
                layer = _layer((b - a) / 2, count, first)
                parts = np.r_[a + layer, b - layer[-2::-1]]
            parts[0] = a
            pieces.append(parts[:-1])
        return np.concatenate([*pieces, [planes[-1] / 100]])

    edges = tuple(axis(planes) for planes in PLANES)
    x, y, z = np.ix_(*((e[1:] + e[:-1]) / 2 for e in edges))
    solid = (
        (x > 0.21)
        & (x < 0.79)
        & (y > 0.21)
        & (y < 0.79)
        & ((x < 0.42) | (y < 0.42))
        & (z > 0.28)
    )
    return edges, ~solid


def inlet(t):
    s = min(1.0, t / 0.006)
    return 0.1 * s**2 * (3 - 2 * s)


def window(rows):
    return {
        key: (
            max
            if key in ("peak_m_s", "divergence_s_inv", "flux_error_m3_s", "closure_n")
            else lambda values: math.fsum(values) / len(rows)
        )(r[key] for r in rows)
        for key in rows[0]
        if key not in ("time_s", "dt_s")
    }


def timestep(first, steps):
    """Return the validated interval in seconds for a first width in metres."""
    if type(steps) is not int or not 2 <= steps <= 16384 or steps % 2:
        raise ValueError("Use an even number of intervals between 2 and 16384")
    dt = 0.012 / steps
    if 0.001 * dt > 0.08 * first**2:
        raise ValueError("Refine time for the explicit diffusion step")
    return dt


def simulate(count, first_mm, steps, *, fields=None):
    first = first_mm / 1000
    dt = timestep(first, steps)
    edges, fluid = grid(count, first)
    flow = Flow(edges, fluid)
    if abs(2 * np.sum(flow.volume[~fluid]) - VOLUME) > 1e-12:
        raise ArithmeticError("Bracket volume mismatch")
    velocity, pressure = flow.projection.apply(flow.rest, 1.0, 1.0)
    potential = flow.drag(pressure, flow.rest, 1.0)
    if (
        abs(potential - flow.pressure_force(pressure)) > 1e-8
        or abs(flow.momentum(velocity) - 1.0) > 1e-8
    ):
        raise ArithmeticError("Inconsistent pressure reaction for unit acceleration")
    state = flow.rest
    rows = []
    means = {}

    def accumulate(ux, p):
        for key, values in (("ux", ux), ("pa", p)):
            tag = window_name + "_" + key
            if tag not in means:
                means[tag] = np.zeros_like(values)
            means[tag] += values / (steps // 2)

    for i in range(steps):
        window_name = "ramp" if i < steps // 2 else "hold"
        end = (i + 1) * dt
        speed = inlet(end)
        state, row = flow.step(
            state,
            dt,
            inlet((i + 0.5) * dt),
            speed,
            observe=accumulate if fields is not None else None,
        )
        if (
            not all(map(math.isfinite, row.values()))
            or row["flux_error_m3_s"] > 1e-9
            or row["divergence_s_inv"] > 1e-5
            or row["closure_n"] > 1e-8
            or abs(flow.momentum(state) - speed) > 1e-9
            or dt * row["peak_m_s"] / first > 0.5
        ):
            raise ArithmeticError(f"Invalid flow at step {i + 1}: {row}")
        rows.append(dict(time_s=end, dt_s=dt, **row))
    if fields is not None:
        with Path(fields).open("xb") as f:
            np.savez_compressed(f, count=count, first_mm=first_mm, steps=steps, **means)
    return dict(
        cells_per_band=count,
        first_mm=first_mm,
        steps=steps,
        half_shape=list(fluid.shape),
        half_fluid_cells=int(fluid.sum()),
        inertia_m3=potential,
        ramp=window(rows[: steps // 2]),
        hold=window(rows[steps // 2 :]),
        rows=rows,
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("count", type=int)
    parser.add_argument("first_mm", type=float)
    parser.add_argument("steps", type=int)
    parser.add_argument(
        "--fields", type=Path, help="Save window means in a new NPZ file"
    )
    args = parser.parse_args()
    try:
        print(
            json.dumps(
                simulate(args.count, args.first_mm, args.steps, fields=args.fields),
                indent=2,
                allow_nan=False,
            )
        )
    except (ValueError, ArithmeticError, OSError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
