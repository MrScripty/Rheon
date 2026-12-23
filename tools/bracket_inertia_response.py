"""Goal-specific pressure bounds for the six tangential accelerations.

Use a mesh fitted to the source discontinuities as well as the bracket.
The dual fields need only be admissible. Their residual controls how
much the inlet energy gap affects each pressure functional.
"""

import argparse
import csv
import math
import sys

import numpy as np

from bracket_inertia import evaluate, fitted_grid
from bracket_inertia_bands import bands
from bracket_inertia_dual import dual
from bracket_inertia_flux import _imbalance
from bracket_inertia_moments import Moments
from bracket_inertia_recovery import _linear_modes, _ends


def _dual_grid(size):
    knots = [
        set(p)
        for p in (
            (0.0, 0.21, 0.42, 0.79, 1.0),
            (0.0, 0.21, 0.42, 0.79, 1.0),
            (0.0, 0.28, 0.5),
        )
    ]
    for *_, box in bands():
        for k, interval in zip(knots, box, strict=True):
            k.update(interval)

    def axis(points):
        pieces = []
        for a, b in zip(points, points[1:]):
            count = max(2, round(size * math.sqrt(10 * (b - a))))
            t = np.arange(count) / count
            pieces.append(a + (b - a) * (1 - np.cos(np.pi * t)) / 2)
        return np.concatenate([*pieces, [points[-1]]])

    edges = tuple(axis(sorted(points)) for points in knots)
    x, y, z = np.ix_(*(0.5 * (a[1:] + a[:-1]) for a in edges))
    solid = (
        (0.21 < x)
        & (x < 0.79)
        & (0.21 < y)
        & (y < 0.79)
        & ((x < 0.42) | (y < 0.42))
        & (z > 0.28)
    )
    return edges, ~solid


def _correct(edges, fluid, d, mask, trial, moments):
    """Integrate the full-domain response with prescribed negative acceleration."""
    widths = tuple(np.diff(e) for e in edges)
    h = np.ix_(*widths)
    volume = h[0] * h[1] * h[2] * fluid
    support = 2 * float(np.sum(volume[mask]))
    r, flux = trial
    if np.any(r[-1]) or np.any(flux[0][0]) or np.max(abs(_imbalance(flux))) > 1e-13:
        raise ArithmeticError("Dual boundary or divergence mismatch")
    # U is +X through the inlet. Integral U·grad(r) = -integral_inlet r.
    face = (r[0, :-1, :-1] + r[0, 1:, :-1] + r[0, :-1, 1:] + r[0, 1:, 1:]) * 0.25
    inlet = -2 * float(np.sum(face * h[1][0] * h[2][0]))
    center = inlet - (support if d == 0 else 0.0)
    squared = 0.0
    for axis, field in enumerate(flux):
        # b = e_d * mask. Expand b - grad(r) - T per cell.
        coeff = _linear_modes(np.diff(r, axis=axis) / h[axis], skip=axis)
        area = h[axis - 1] * h[axis - 2]
        left, right = _ends(field / area, axis)
        coeff[0, 0, 0] += (left + right) * 0.5
        if d == axis:
            coeff[0, 0, 0] -= mask
        coeff[tuple(int(i == axis) for i in range(3))] = (right - left) * 0.5
        for key, c in coeff.items():
            center -= 2 * float(np.sum((c * fluid) * moments.values[axis][key]))
            squared += 2 * float(np.sum(volume * c * c)) / (3 ** sum(key))
    if (
        not math.isfinite(center)
        or not math.isfinite(squared)
        or not 0 <= squared <= support * (1 + 1e-10)
    ):
        raise ArithmeticError("Invalid or unhelpful dual trial")
    return center, squared, support


def responses(n, size, grading=2.25):
    grid, fluid = _dual_grid(size)
    edges, _ = fitted_grid(n, grading)
    moments = Moments(grid, edges)
    inlet = evaluate(n, grading, on_potential=moments.potential, on_flux=moments.flux)
    gap = inlet["width_m3"]
    for axis, depth, d, box in bands():
        mask = np.ones_like(fluid)
        for a, coords, (low, high) in zip(range(3), grid, box, strict=True):
            if low not in coords or high not in coords:
                raise ValueError("Band is missing a fitted plane")
            side = (coords[:-1] >= low) & (coords[1:] <= high)
            mask &= np.moveaxis(side[:, None, None], 0, a)
        trial = dual(grid, fluid, d, mask)
        center, squared, volume = _correct(grid, fluid, d, mask, trial, moments)
        radius = 0.5 * math.sqrt(gap * squared)
        yield dict(
            divisions=n,
            grading=grading,
            dual_size=size,
            dual_wet_cells=int(fluid.sum()),
            normal=axis,
            depth_m=depth,
            volume_m3=volume,
            lower_n=center - radius,
            upper_n=center + radius,
            dual_defect_m3=squared,
            gap_m3=gap,
        )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("divisions", type=int)
    parser.add_argument("size", type=int)
    parser.add_argument("--grading", type=float, default=2.25)
    args = parser.parse_args()
    if not (
        1 <= args.divisions <= 48 and 1 <= args.size <= 12 and 1 <= args.grading <= 3
    ):
        parser.error(
            "Choose 1..48 inlet divisions, 1..12 dual size and grading in [1,3]"
        )
    writer = None
    for r in responses(args.divisions, args.size, args.grading):
        if not writer:
            writer = csv.DictWriter(sys.stdout, fieldnames=list(r), lineterminator="\n")
            writer.writeheader()
        writer.writerow(r)
        sys.stdout.flush()


if __name__ == "__main__":
    main()
