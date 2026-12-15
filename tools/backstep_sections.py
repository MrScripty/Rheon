"""Compare measured flow through horizontal slabs from 4 to 6 step heights.

Use pinned parallel-wall profiles with H = 1 m, Uref = 1 m/s, rho = 1 kg/m³.
Each row covers two measured heights. Positive V points up. The 2D continuity
estimate of V(top) minus V(base) uses the two end U profiles over that slab.
The printed-digit bound assumes rounding of U and V to 0.001 and covers only
that rounding. The endpoint-only V difference tests X quadrature sensitivity.
Neither comparison supplies experimental error bars.

Pressure uses floor taps as a proxy, assuming the same pressure difference
through the slab. The measured u'² carries isotropic stress, part of which
enters modified pressure in SST. Compare pressure and normal terms together.
Horizontal transfers are positive downwards, axial differences positive into
the region. Optional CFL3D SSTm data have lower-wall Cp throughout the region
and U and u'v' only at the outer stations.
Blank CFD entries have no matching profiles. All inputs are read offline.
Station shear changes are downstream minus upstream in −rho u'v'.
"""

import argparse
import csv
from itertools import combinations, pairwise
import math
from pathlib import Path
import sys

import backstep_cfl3d
from backstep_compare import sampler
from backstep_inlet import slab_mean
from backstep_wake import HEIGHTS, STATIONS, load

OUTER = (4, 6)
REACHES = (*pairwise(x for x in STATIONS if OUTER[0] <= x <= OUTER[1]), OUTER)
PRINT_STEP = 0.001


def velocity_integrals(points, y0, y1):
    """Integrals of U and U² over a covered interval for piecewise linear U."""
    points = tuple(points)
    if not points or not points[0][0] <= y0 <= y1 <= points[-1][0]:
        raise ValueError("Velocity integral outside profile or reversed")
    u = sampler(points)
    section = [(y0, u(y0)), *((y, v) for y, v in points if y0 < y < y1), (y1, u(y1))]
    flux = math.fsum(
        (high - low) * (p + q) / 2 for (low, p), (high, q) in pairwise(section)
    )
    # Squaring the interpolant gives a quadratic, even at a U sign change.
    momentum = math.fsum(
        (high - low) * (p * p + p * q + q * q) / 3
        for (low, p), (high, q) in pairwise(section)
    )
    return flux, momentum


def _curve(wake, x, key):
    return [(p.y, getattr(p, key)) for p in wake.profiles[x]]


def _surface(wake, a, b, y):
    """Average products at the stations with their actual X spacing."""
    xs = [x for x in STATIONS if a <= x <= b]
    u, v, shear = {}, {}, {}
    for x in xs:
        u[x] = sampler(_curve(wake, x, "u"))(y)
        v[x] = sampler(_curve(wake, x, "v"))(y)
        shear[x] = -sampler(_curve(wake, x, "uv"))(y)
    return dict(
        observed_v=slab_mean(v.get, xs),
        observed_advection_pa=slab_mean(lambda x: -u[x] * v[x], xs),
        observed_modeled_pa=slab_mean(shear.get, xs),
        observed_station_shear_change_pa=shear[b] - shear[a],
    )


def _velocity_change(profiles, a, b, lo, hi):
    left, left_square = velocity_integrals(profiles[a], lo, hi)
    right, right_square = velocity_integrals(profiles[b], lo, hi)
    return (left - right) / (b - a), (left_square - right_square) / (b - a)


def _slab(wake, a, b, lo, hi):
    bottom = _surface(wake, a, b, lo)
    top = _surface(wake, a, b, hi)
    delta = top["observed_v"] - bottom["observed_v"]
    implied, axial = _velocity_change(
        {x: _curve(wake, x, "u") for x in (a, b)}, a, b, lo, hi
    )
    left, right = (sampler(_curve(wake, x, "uu")) for x in (a, b))
    heights = [lo, *(y for y in HEIGHTS if lo < y < hi), hi]
    uu = 0.0
    if hi > lo:
        uu = (
            (hi - lo)
            * slab_mean(lambda high: left(high) - right(high), heights)
            / (b - a)
        )
    return dict(
        **top,
        observed_delta_v_m_s=delta,
        observed_delta_v_from_u_m_s=implied,
        observed_v_slab_error=delta - implied,
        observed_axial_slab_pa=axial,
        observed_uu_slab_pa=uu,
        observed_base_advection_pa=bottom["observed_advection_pa"],
        observed_base_modeled_pa=bottom["observed_modeled_pa"],
    )


def _pressure(cp, a, b, thickness):
    return 0.5 * (cp(a) - cp(b)) * thickness / (b - a)


def mean(wake, a, b, y):
    """Match the solver's cumulative regions. Slab terms start at y/H = 0.1."""
    if (a, b) not in REACHES or not 0 < y <= HEIGHTS[-1]:
        raise ValueError("Outside the measured wake sections")
    cf = sampler([(p.x, p.cf) for p in wake.reference.friction])
    floor = [a, *(p.x for p in wake.reference.friction if a < p.x < b), b]
    low = HEIGHTS[0]
    # Use the shared section schema even for mesh levels below coverage.
    result = _slab(wake, a, b, low, max(y, low))
    left, right = (wake.profiles[x][0].u for x in (a, b))
    gap = low * (left - right) / (b - a)
    result["observed_v_continuity"] = result["observed_delta_v_from_u_m_s"] + gap / 2
    result["observed_v_flat"] = result["observed_delta_v_from_u_m_s"] + gap
    if y < low:
        result = dict.fromkeys(result)
    result["observed_wall_pa"] = -0.5 * slab_mean(cf, floor)
    cp = sampler([(p.x, p.cp) for p in wake.reference.bottom])
    result["observed_floor_pressure_pa"] = _pressure(cp, a, b, y)
    return result


def _cfl3d(cfd, a, b, lo, hi):
    result = dict(
        cfl3d_delta_v_from_u_m_s=None,
        cfl3d_delta_v_sparse_m_s=None,
        cfl3d_axial_slab_pa=None,
        cfl3d_station_shear_change_pa=None,
    )
    if cfd is None or (a, b) != OUTER:
        return result
    sparse = {}
    for x in (a, b):
        velocity = sampler(cfd.u[x])
        sparse[x] = [(y, velocity(y)) for y in HEIGHTS]
    delta, axial = _velocity_change(cfd.u, a, b, lo, hi)
    result.update(
        cfl3d_delta_v_from_u_m_s=delta,
        cfl3d_delta_v_sparse_m_s=_velocity_change(sparse, a, b, lo, hi)[0],
        cfl3d_axial_slab_pa=axial,
        # At unit density tau(b) - tau(a) = uv(a) - uv(b).
        cfl3d_station_shear_change_pa=sampler(cfd.uv[a])(hi) - sampler(cfd.uv[b])(hi),
    )
    return result


def sections(wake, cfd=None):
    rows = []
    cp = sampler([(p.x, p.cp) for p in wake.reference.bottom])
    cfd_cp = sampler(cfd.cp, wall=True) if cfd else None
    for a, b in REACHES:
        left, right = (sampler(_curve(wake, x, "v")) for x in (a, b))
        for lo, hi in combinations(HEIGHTS, 2):
            # With nonnegative trapezoid weights each difference of two
            # rounded velocities can err by at most one last-place unit.
            row = dict(
                x0=a,
                x1=b,
                y0=lo,
                y1=hi,
                **_slab(wake, a, b, lo, hi),
                observed_floor_pressure_slab_pa=_pressure(cp, a, b, hi - lo),
                endpoint_delta_v_m_s=(left(hi) - left(lo) + right(hi) - right(lo)) / 2,
                rounding_bound_m_s=PRINT_STEP * (1 + (hi - lo) / (b - a)),
                **_cfl3d(cfd, a, b, lo, hi),
                cfl3d_floor_pressure_slab_pa=(
                    _pressure(cfd_cp, a, b, hi - lo) if cfd_cp else None
                ),
            )
            if not all(value is None or math.isfinite(value) for value in row.values()):
                raise ValueError("Nonfinite section comparison")
            rows.append(row)
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("reference", type=Path)
    parser.add_argument("--cfl3d", type=Path)
    args = parser.parse_args()
    try:
        wake = load(args.reference)
        cfd = backstep_cfl3d.load(args.cfl3d) if args.cfl3d else None
        rows = sections(wake, cfd)
    except (OSError, ValueError, ArithmeticError) as exc:
        parser.error(str(exc))
    writer = csv.DictWriter(sys.stdout, fieldnames=rows[0].keys(), lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)


if __name__ == "__main__":
    main()
