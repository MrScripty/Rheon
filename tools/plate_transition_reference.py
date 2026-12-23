"""Half-space solution for the stationary plate and a smooth 6 ms ramp.

The fluid starts from rest. A uniform body acceleration sets the speed
far from the wall to 0.1 (3q² − 2q³) m/s with q = min(t/0.006, 1).
Positive shear is the force of the upper fluid on the wall per unit area.
"""

import math


RAMP_S = .006
SPEED_M_S = .1
RHO_KG_M3 = 1.
MU_PA_S = .001
SCALE_PA = SPEED_M_S * math.sqrt(RHO_KG_M3*MU_PA_S/(math.pi*RAMP_S))
LENGTH_M = 2*math.sqrt(MU_PA_S*RAMP_S/RHO_KG_M3)


def _time(t):
    r = t/RAMP_S
    if r < 0. or not math.isfinite(r):
        raise ValueError("Expected a finite nonnegative time in seconds")
    return r


def shear_pa(t):
    """Instantaneous shear from the integral of 6q(1−q)/√(r−q)."""
    r = _time(t)
    if r <= 1.:
        return SCALE_PA * 8*r*math.sqrt(r)*(1.-.8*r)
    # x = √(r−q) removes the endpoint singularity. The width of the
    # integration interval is √r − √(r−1), evaluated by rationalization.
    d = 1/(math.sqrt(r) + math.sqrt(r-1))
    return SCALE_PA * 2*d*(1.-d**4/5)


def cumulative_impulse_pa_s(t):
    """Integrate wall shear from rest via the kernel 12q(1−q)√(r−q)."""
    r = _time(t)
    if r <= 1.:
        factor = (16/35)*r**2.5*(7-4*r)
    else:
        d = 1/(math.sqrt(r) + math.sqrt(r-1))
        factor = (1. + .4*d**4 - d**8/35)/d
    return SCALE_PA * RAMP_S * factor


# Positive nodes and weights of the symmetric 12-point Gauss-Legendre rule.
_GAUSS = (
    (.12523340851146892, .24914704581340279),
    (.36783149899818019, .23349253653835481),
    (.58731795428661745, .20316742672306592),
    (.76990267419430469, .16007832854334623),
    (.90411725637047486, .10693932599531843),
    (.98156063424671925, .04717533638651183),
)


def _mean(f, start, width):
    half = .5*width
    center = start + half
    return .5*math.fsum(w*(f(center-half*x) + f(center+half*x)) for x, w in _GAUSS)


def _mean_erf(lo, hi, length):
    # erfc(6) < 2.2e-17. This also avoids ratios with tiny diffusion lengths.
    if lo >= 6*length:
        return 1.
    a, width = lo/length, (hi-lo)/length
    if width < .25:
        # A difference of almost equal primitives loses the wall gradient
        # in thin cells. Integrate the smooth kernel directly in this case.
        return _mean(math.erf, a, width)
    b = hi/length
    # Primitive z erf(z) + exp(−z²)/√π, rearranged to avoid b*erf(b)
    # for wide cells extending well outside the viscous layer.
    top = math.erf(b)
    return top + (a*(top-math.erf(a)) +
                  (math.exp(-b*b)-math.exp(-a*a))/math.sqrt(math.pi))/width


def cell_average_m_s(t, lo_m, hi_m):
    """Average the tangential speed over a wet interval above the plate.

    A speed increment applied at qR contributes erf(y/(2√(νR)√(r−q))).
    Convolve its spatial mean with dU after substituting x = √(r−q).
    """
    r = _time(t)
    if not 0. <= lo_m < hi_m < math.inf:
        raise ValueError("Expected finite cell bounds in metres with 0 <= lo_m < hi_m")
    if r == 0.:
        return 0.
    s = min(r, 1.)
    if lo_m >= 6*LENGTH_M*math.sqrt(r):
        return SPEED_M_S*s*s*(3-2*s)
    base = math.sqrt(r-s)
    span = s/(math.sqrt(r) + base)

    def integrand(v):
        x = base + span*v
        # Factor q = r−x² around the oldest contribution for accuracy.
        q = (1.-v)*(s + span*span*v)
        return x*q*(1.-q)*_mean_erf(lo_m, hi_m, LENGTH_M*x)

    # On each panel the diffusion length changes by at most a factor two.
    # Stop subdividing when the positive spatial limits have saturated
    # erf, or the remaining integration width reaches roundoff.
    edge = lo_m if lo_m else hi_m
    stop = max(base, edge/(6*LENGTH_M), span*math.ulp(1.))
    width = 1.
    panels = []
    while span*width > stop:
        width *= .5
        panels.append(width*_mean(integrand, width, width))
    panels.append(width*_mean(integrand, 0., width))
    return 12*SPEED_M_S*span*math.fsum(panels)
