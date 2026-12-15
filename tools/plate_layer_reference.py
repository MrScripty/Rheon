"""Tangential stress transmitted across a plane above the smooth-ramp plate.

In the stationary half-space the acceleration U'(s) acts throughout the
fluid. At positive age b the stress per unit velocity increment at depth y
is sqrt(ρ μ / (π b)) exp(−y²/(4νb)). Convolve this kernel with U' to get
stress, or with U to get impulse since U(0) = 0. Both integrals are positive,
including in the tail where subtracting bulk momenta loses the impulse.
"""

from functools import lru_cache
import math

from plate_transition_reference import LENGTH_M, RAMP_S, SCALE_PA


# Sixteen-point Gauss-Legendre rule mapped to [0,1].
_RULE = tuple(
    ((1 + sign * node) / 2, weight / 2)
    for node, weight in (
        (0.09501250983763744, 0.1894506104550685),
        (0.2816035507792589, 0.1826034150449236),
        (0.4580167776572274, 0.16915651939500254),
        (0.6178762444026438, 0.14959598881657673),
        (0.755404408355003, 0.12462897125553387),
        (0.8656312023878318, 0.09515851168249278),
        (0.9445750230732326, 0.06225352393864789),
        (0.9894009349916499, 0.027152459411754095),
    )
    for sign in (-1, 1)
)


def _panels(z, base, width):
    """Integrate in v where x = base + width*v is the square root of age.

    Start at the oldest contribution. Limit each panel to a factor of
    two in x and a change of eight in the Gaussian exponent. At the
    wall only the polynomial remains and one panel is exact.
    """
    if not z:
        yield 0.0, 1.0
        return
    ratio = z / (base + width)
    stop = min(746.0, ratio * ratio + 52)
    end = 1.0
    while end > math.ulp(1.0):
        x = base + width * end
        ratio = z / x
        if ratio * ratio >= stop:
            break
        # Solve (z / (x - dx))² = (z / x)² + 8 for dx.
        dx = x * min(0.5, 1 - ratio / math.sqrt(ratio * ratio + 8))
        span = min(end, dx / width)
        end -= span
        yield end, span


@lru_cache(maxsize=512)
def _solution(t, depth_m):
    r = t / RAMP_S
    if r < 0 or not math.isfinite(r):
        raise ValueError("Expected a finite nonnegative time in seconds")
    if not 0 <= depth_m < math.inf:
        raise ValueError("Expected a finite nonnegative depth in metres")
    if not r:
        return 0.0, 0.0
    z = depth_m / LENGTH_M
    # q is the dimensionless release time. x = sqrt(r-q) cancels the
    # inverse square root in the kernel. Rationalize the width of the
    # ramp panel so short histories remain resolved even late in the hold.
    s = min(1.0, r)
    base = math.sqrt(r - s)
    width = s / (math.sqrt(r) + base)
    stresses, impulses = [], []
    for low, span in _panels(z, base, width):
        for node, weight in _RULE:
            v = low + span * node
            ratio = z / (base + width * v)
            kernel = weight * span * math.exp(-ratio * ratio)
            q = (1 - v) * (s + width * width * v)
            stresses.append(kernel * 6 * q * (1 - q))
            impulses.append(kernel * q * q * (3 - 2 * q))
    shear = width * math.fsum(stresses)
    impulse = width * math.fsum(impulses)
    # During the hold U'=0 and U is constant. The primitive is accurate
    # near the wall. For large z/base integrate the positive tail directly.
    if base:
        ratio = z / base
        if ratio <= 1:
            impulse += base * (
                math.exp(-ratio * ratio) - math.sqrt(math.pi) * ratio * math.erfc(ratio)
            )
        else:
            tail = []
            for low, span in _panels(z, 0.0, base):
                for node, weight in _RULE:
                    ratio = z / (base * (low + span * node))
                    tail.append(span * weight * math.exp(-ratio * ratio))
            impulse += base * math.fsum(tail)
    return 2 * SCALE_PA * shear, 2 * SCALE_PA * RAMP_S * impulse


def shear_pa(t, depth_m):
    """Instantaneous positive-X stress on the fluid below the plane, in Pa."""
    return _solution(t, depth_m)[0]


def cumulative_impulse_pa_s(t, depth_m):
    """Time integral of the positive-X stress from rest, in Pa·s."""
    return _solution(t, depth_m)[1]
