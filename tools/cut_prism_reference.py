"""Fitted, fully coupled reference forces on eight bands of a periodic prism.

Usage: python3 tools/cut_prism_reference.py diamond 12 512 --grading 3
The independent solution on the lower half is reflected across the centre.
"""

import argparse
import csv
import math
import sys

import numpy as np

import diamond_fem
import prism_fem
from prism_reference import Integrator, mesh, speed


class Square(prism_fem.Model):
    """Integrate the aligned control in bands of equal physical wall area."""

    def _traces(self, v, p, x, y, i, j, planes, mu, obstacle):
        super()._traces(v, p, x, y, i, j, planes, mu, obstacle)
        left, right, bottom = planes
        # Pressure is linear on each vertical edge. Split a crossing edge
        # before evaluating its midpoint. The first two bins run downward.
        self._p_rows = np.zeros((4, len(self.pressure_xy)))
        for k in range(4):
            front = k < 2
            index = (x[i + 1] == left) if front else (x[i] == right)
            ids = p[index, int(front) :: 2]
            low = y[j[index]]
            high = y[j[index] + 1]
            start = bottom + (1 - k if front else k - 2) / 16
            a = np.maximum(low, start)
            b = np.minimum(high, start + 1 / 16)
            length = np.maximum(b - a, 0.0) * (1.0 if front else -1.0)
            t = ((a + b) / 2 - low) / (high - low)
            self._p_rows[k] = prism_fem._integral(
                ids,
                length[:, None] * np.column_stack((1 - t, t)),
                len(self.pressure_xy),
            )
        # On the underside integrate −μ(∂y u + ∂x v). The two-point
        # Gauss rule is exact for each clipped quadratic trace.
        m = len(self.velocity_xy)
        self._v_rows = np.zeros((4, 2 * m))
        under = y[j + 1] == bottom
        lo = x[i[under]]
        hi = x[i[under] + 1]
        h = y[j[under] + 1] - y[j[under]]
        for k in range(4):
            start = left + k / 16
            a = np.maximum(lo, start)
            b = np.minimum(hi, start + 1 / 16)
            mask = b > a
            ids = v[under][mask]
            width = (b - a)[mask]
            delta = (hi - lo)[mask]
            mid = ((a + b)[mask] / 2 - lo[mask]) / delta
            for sign in (-1.0, 1.0):
                t = mid + sign * width / (2 * math.sqrt(3) * delta)
                basis = np.column_stack(
                    ((1 - t) * (1 - 2 * t), 4 * t * (1 - t), t * (2 * t - 1))
                )
                slope = np.column_stack((4 * t - 3, 4 - 8 * t, 4 * t - 1))
                wu = -(0.5 * mu * width / h[mask])[:, None] * np.kron(
                    [1.0, -4.0, 3.0], basis
                )
                wv = -(0.5 * mu * width / delta)[:, None] * slope
                self._v_rows[k, :m] += prism_fem._integral(ids, wu, m)
                self._v_rows[k, m:] += prism_fem._integral(ids[:, 6:], wv, m)

    def wall_bins(self, velocity, pressure):
        bins = np.zeros((8, 2))
        bins[:4, 0] = self._p_rows @ pressure
        bins[4:, 1] = self._v_rows @ velocity
        return bins


def reference(shape, divisions, steps, grading=3.0, shift_m=0.0):
    if type(steps) is not int or not 4 <= steps <= 8192 or steps % 2:
        raise ValueError("Expected an even reference clock between 4 and 8192 steps")
    if shape == "diamond":
        model = diamond_fem.Model(divisions, grading, shift_x=shift_m)
    elif shape == "square":
        model = Square(*mesh(divisions, grading, shift_m), shift_x=shift_m)
    else:
        raise ValueError("Unknown prism orientation")
    flow = Integrator(model, steps)
    current = older = np.zeros(flow.size)
    rows = []
    for step in range(1, steps + 1):
        nxt, pressure, convection = flow.advance(current, older, speed(step / steps))
        record = flow.interval(step, current, nxt, pressure, convection)
        bins = 2 * model.wall_bins((nxt + current) / 2, pressure).reshape(8, 2)
        forces = [record["pressure_n"], record["shear_n"]]
        if not np.allclose(bins.sum(axis=0), forces, atol=1e-11, rtol=1e-11):
            raise ArithmeticError(f"Force partition mismatch on step {step}")
        row = dict(
            shape=shape,
            divisions=divisions,
            grading=grading,
            steps=steps,
            shift_m=shift_m,
            **record,
        )
        for k, (p, s) in enumerate(bins):
            row[f"p{k}_n"] = float(p)
            row[f"s{k}_n"] = float(s)
        rows.append(row)
        older, current = current, nxt
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("shape", choices=["square", "diamond"])
    parser.add_argument("divisions", type=int)
    parser.add_argument("steps", type=int)
    parser.add_argument("--grading", type=float, default=3.0)
    parser.add_argument("--shift-m", type=float, default=0.0)
    try:
        rows = reference(**vars(parser.parse_args()))
    except (ArithmeticError, ValueError, RuntimeError) as exc:
        parser.error(str(exc))
    writer = csv.DictWriter(sys.stdout, fieldnames=list(rows[0]), lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)


if __name__ == "__main__":
    main()
