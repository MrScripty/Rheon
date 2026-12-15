"""Pressure response in X to prescribed tangential accelerations at three walls.

Use the two admissible fields from the inlet problem, with the same fitted
cells. Integrate their x or y components over rectangular wet bands. The
Prager–Synge identity gives a common L2 radius for the midpoint field.
"""

import argparse
import csv
import math
import sys

import numpy as np

from bracket_inertia import evaluate, fitted_grid
from bracket_inertia_recovery import _ends


def bands():
    """Negative tangent, box in the lower half. The opposite half is mirrored."""
    for depth in (1 / 32, 1 / 128):
        face = (0.21 - depth, 0.21)
        yield "x", depth, 1, (face, (0.5, 0.75), (0.3125, 0.5))
        yield "y", depth, 0, ((0.25, 0.75), face, (0.3125, 0.5))
        yield "z", depth, 0, ((0.25, 0.75), (0.25, 0.375), (0.28 - depth, 0.28))


class Band:
    """Exact integrals of the one-dimensional modes on each intersected cell."""

    def __init__(self, edges, interval):
        self.volume = 2 * math.prod(b - a for a, b in interval)
        slices = []
        self.modes = []
        self.derivatives = []
        for axis, (a, b) in zip(edges, interval, strict=True):
            i = np.searchsorted(axis, a, side="right") - 1
            j = np.searchsorted(axis, b, side="left")
            if not a < b or not 0 <= i < j < len(axis):
                raise ValueError("Band must lie inside fitted grid")
            slices.append(slice(i, j))
            x = axis[i:j]
            h = np.diff(axis[i : j + 1])
            low = 2 * (np.maximum(x, a) - x) / h - 1
            high = 2 * (np.minimum(axis[i + 1 : j + 1], b) - x) / h - 1
            width = h * (high - low) / 2
            self.modes.append(
                (
                    width,
                    width * (high + low) / 2,
                    width * (high * high + high * low + low * low - 1) / 2,
                )
            )
            self.derivatives.append(
                (None, high - low, 1.5 * (high - low) * (high + low))
            )
        self.box = tuple(slices)

    def integrate(self, field, indices, derivative=None):
        wx, wy, wz = (
            self.derivatives[d][n] if derivative == d else self.modes[d][n]
            for d, n in enumerate(indices)
        )
        return 2 * float(np.einsum("i,j,k,ijk", wx, wy, wz, field[self.box]))

    def potential(self, d, base, extra, scale):
        # Velocity is minus the gradient of the unit pressure field.
        def part(modes):
            return math.fsum(self.integrate(c, i, d) for i, c in modes.items() if i[d])

        return -(part(base) + scale * part(extra))

    def flux(self, d, normal, slopes, bubble, scale):
        def unit(i):
            return tuple(int(k == i) for k in range(3))

        zero = (0, 0, 0)

        def linear(face, indices):
            lo, hi = _ends(face, d)
            along = tuple(n + v for n, v in zip(indices, unit(d), strict=True))
            return (
                self.integrate(lo, indices)
                + self.integrate(hi, indices)
                - self.integrate(lo, along)
                + self.integrate(hi, along)
            ) / 2

        tangential = math.fsum(
            linear(s, unit(k)) for (axis, k), s in slopes.items() if d == axis
        )
        bubble_part = self.integrate(
            bubble[d], tuple(2 * v for v in unit(d))
        ) - self.integrate(bubble[d], zero)
        return linear(normal[d], zero) + scale * (tangential + bubble_part)


def reference(n, grading=2.25):
    edges, fluid = fitted_grid(n, grading)
    regions = [(axis, depth, d, Band(edges, box)) for axis, depth, d, box in bands()]
    if any(not fluid[r.box].all() for _, _, _, r in regions):
        raise ValueError("Acceleration support cuts the solid")
    potential = []
    flux = []

    def collect_p(*args):
        potential.extend(r.potential(d, *args) for _, _, d, r in regions)

    def collect_q(*args):
        flux.extend(r.flux(d, *args) for _, _, d, r in regions)

    trial = evaluate(n, grading, on_potential=collect_p, on_flux=collect_q)
    gap = trial["width_m3"]
    for (axis, depth, d, r), p, q in zip(regions, potential, flux, strict=True):
        # Pressure on the solid is integral (e_x - U) dot b. Here b=-e_d.
        offset = r.volume if d == 0 else 0.0
        center = (p + q) / 2 - offset
        radius = 0.5 * math.sqrt(gap * r.volume)
        if (
            not all(map(math.isfinite, (center, radius)))
            or abs(p - q) > 2 * radius + 1e-14
        ):
            raise ArithmeticError("Inconsistent fields for this band")
        yield dict(
            divisions=n,
            grading=grading,
            normal=axis,
            depth_m=depth,
            volume_m3=r.volume,
            lower_n=center - radius,
            upper_n=center + radius,
            potential_n=p - offset,
            flux_n=q - offset,
            gap_m3=gap,
        )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("divisions", type=int)
    parser.add_argument("--grading", type=float, default=2.25)
    args = parser.parse_args()
    if not 1 <= args.divisions <= 48 or not 1 <= args.grading <= 3:
        parser.error("Choose divisions in 1..48 and grading in [1,3]")
    rows = list(reference(args.divisions, args.grading))
    out = csv.DictWriter(sys.stdout, fieldnames=list(rows[0]), lineterminator="\n")
    out.writeheader()
    out.writerows(rows)


if __name__ == "__main__":
    main()
