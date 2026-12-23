"""Isolate one tangential velocity component at the outer no-slip wall.

    python3 -B tools/stokes_wall.py > wall.csv

The continuous profile is fixed across grids. Only wall-normal diffusion
is retained. This is a one-dimensional verification model, independent
of the three-dimensional material and Stokes timesteppers.
"""

import csv
from fractions import Fraction as Q
from functools import lru_cache
import math
import sys


MU = 0.002
RHO = 2.0
PERIOD = 0.008


def polynomial(planes):
    """Squared product of distances to the given planes in centimetres."""
    p = [Q(1)]
    for q in planes * 2:
        p = [a - Q(q, 100) * b for a, b in zip([0, *p], [*p, 0], strict=True)]
    return p


def evaluate(p, x):
    result = 0
    for a in reversed(p):
        result = result * x + a
    return result


def primitive(p):
    return [0, *(a / i for i, a in enumerate(p, 1))]


def derivative(p):
    return [a * i for i, a in enumerate(p) if i]


@lru_cache
def target(n):
    """Exact slab averages for the Y velocity through the 128³ peak face."""
    xy = polynomial([0, 21, 42, 79, 100])
    z = polynomial([0, 28, 72, 100])
    lo, hi = Q(65, 128), Q(66, 128)
    mean_z = (evaluate(primitive(z), hi) - evaluate(primitive(z), lo)) / (hi - lo)
    mean_dz = (evaluate(z, hi) - evaluate(z, lo)) / (hi - lo)
    scale = 30_000_000_000 * evaluate(xy, Q(118, 128))
    profile = [
        scale * (Q(4, 5) * a * mean_dz - b * mean_z)
        for a, b in zip(xy, [*derivative(xy), 0], strict=True)
    ]
    slope = derivative(profile)

    def averages(integral):
        f = [evaluate(integral, Q(i, n)) for i in range(n + 1)]
        return tuple(float((y - x) * n) for x, y in zip(f[:-1], f[1:], strict=True))

    return averages(primitive(profile)), averages(slope), float(evaluate(slope, 1))


def diffusion(u, quadratic):
    """Return dimensionless velocity increments and derivatives times h."""

    def wall(a, b):
        return 3.5 * a - 0.5 * b if quadratic else 2 * a

    grad = [wall(u[0], u[1])]
    grad.extend(b - a for a, b in zip(u[:-1], u[1:], strict=True))
    grad.append(-wall(u[-1], u[-2]))
    change = [b - a for a, b in zip(grad[:-1], grad[1:], strict=True)]
    return change, grad[0], grad[-1]


def strain_loss(u, quadratic):
    """Dimensionless dissipation from interior differences and two wall rows."""

    def end(a, b):
        if quadratic:
            return (b - 1.25 * a) ** 2 + (47 / 16) * a * a
        return (b - a) ** 2 + 2 * a * a

    interior = math.fsum((u[i + 1] - u[i]) ** 2 for i in range(1, len(u) - 2))
    return interior + end(u[0], u[1]) + end(u[-1], u[-2])


def run(n, steps, quadratic):
    if n < 4 or steps < 4:
        raise ValueError("Need at least four slabs and four steps")
    dt = PERIOD / steps
    factor = MU / RHO * dt * n**2
    # The endpoint inequality in voxel-cut-stokes.md gives
    # ||B u||² <= 6 (-u.B u), so r <= 1/3 is sufficient for both rules.
    if factor > 1 / 3:
        raise ValueError("Explicit slab step exceeds the energy bound")
    speed, lap, high = target(n)
    u = [0.0] * n
    theta = math.tau / steps
    peak = shear = impulse = work = 0.0
    for k in range(steps):
        a, b = k * theta, (k + 1) * theta
        mean = (math.cos(a) - math.cos(b)) / theta
        delta, left, right = diffusion(u, quadratic)
        shear = max(shear, MU * abs(right * n - math.sin(a) * high))
        change = [factor * v for v in delta]
        after = [x + y for x, y in zip(u, change, strict=True)]
        # Per unit transverse area. No externally applied work in this stage.
        mass = RHO / n
        impulse = max(
            impulse, abs(mass * math.fsum(change) - dt * MU * n * (right - left))
        )
        loss = dt * MU * n * strain_loss(u, quadratic)
        correction = 0.5 * mass * math.fsum(x * x for x in change)
        energy = (
            0.5 * mass * math.fsum(y * y - x * x for x, y in zip(u, after, strict=True))
        )
        work = max(work, abs(energy + loss - correction))
        if loss < correction or work > 1e-18 or impulse > 1e-16:
            raise ValueError("Inconsistent wall impulse or viscous energy")
        u = [
            v + (math.sin(b) - math.sin(a)) * x - dt * MU / RHO * mean * d
            for v, x, d in zip(after, speed, lap, strict=True)
        ]
        peak = max(
            peak, max(abs(v - math.sin(b) * x) for v, x in zip(u, speed, strict=True))
        )
    return dict(
        n=n,
        steps=steps,
        rule="quadratic" if quadratic else "half-cell",
        speed_max_m_s=peak,
        high_wall_max_pa=shear,
        impulse_defect_ns_m2=impulse,
        viscous_defect_j_m2=work,
    )


if __name__ == "__main__":
    rows = [
        run(n, k, rule)
        for n in (32, 64, 128, 256)
        for k in (16, 32, 64, 128)
        for rule in (False, True)
    ]
    writer = csv.DictWriter(sys.stdout, rows[0], lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)
