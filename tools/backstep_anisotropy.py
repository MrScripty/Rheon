"""Test the in-plane linear eddy viscosity relation on measured 2DBFS profiles.

Use H = 1 m, Uref = 1 m/s and density = 1 kg/m³ as in backstep_growth.
Subtracting normal stresses eliminates the isotropic term without knowing
the spanwise variance. A scalar nonnegative kinematic viscosity would give

    N = (uu − vv)/2 = −νt A,   S = −uv = νt B,
    A = dU/dx − dV/dy,         B = dU/dy + dV/dx.

Fit both components locally with equal weight. Residuals are measured minus
fitted. The signed shear-only estimate S/B is blank when the denominator
can be zero under nearest rounding of the printed mean velocities. The
wrong-sign fields test whether a positive viscosity gives opposite signs.
They are blank for signs unresolved at printed precision. An all_* flag
requires a resolved mismatch for every available pair of stencils.

Use interior knots at x/H = 1.5 through 5.5 and y/H = 0.15 through 1.7.
Report dU/dx + dV/dy as a check on the gradients without imposing planar
continuity. The centered derivative fits a local quadratic
to three nonuniform knots. Independently vary x and y derivatives using
adjacent secants and a wider quadratic skipping each nearest neighbor
where possible. Stencil ranges and printed precision are sensitivity
checks. They omit experimental uncertainty and unresolved gradients.
"""

import argparse
import csv
from itertools import pairwise, product
import math
from pathlib import Path
import sys
from typing import NamedTuple

import backstep_growth


# Table C.5 prints U/Ur and V/Ur to 0.001, second moments × 1000 to 0.01.
VELOCITY_STEP = 0.001
STRESS_HALF_STEP = 0.000005


class Derivative(NamedTuple):
    du: float
    dv: float
    rounding: float


def derivatives(grid, points, index):
    """Derivative of both means at an interior knot, on each available stencil."""
    result = {}
    for skip in (1, 2):
        if index < skip or index + skip >= len(grid):
            if skip == 1:
                raise ValueError("Expected an interior station")
            break
        lo, hi = index - skip, index + skip
        left, mid, right = points[lo], points[index], points[hi]
        h, k = grid[index] - grid[lo], grid[hi] - grid[index]

        def estimate(back, ahead):
            # Coefficients of the three samples are -back, back-ahead,
            # ahead. Half a digit times their L1 norm bounds rounding.
            return Derivative(
                back * (mid.u - left.u) + ahead * (right.u - mid.u),
                back * (mid.v - left.v) + ahead * (right.v - mid.v),
                VELOCITY_STEP * max(back, ahead),
            )

        centered = estimate(k / (h * (h + k)), h / (k * (h + k)))
        if skip == 1:
            result["centered"] = centered
            result["backward"] = estimate(1 / h, 0)
            result["forward"] = estimate(0, 1 / k)
        else:
            result["wide"] = centered
    return result


def fit(normal, shear, a, b, rounding):
    """Project the observed (N, S) onto the ray along (−A, B) in stress space."""
    if rounding < 0 or not all(map(math.isfinite, (normal, shear, a, b, rounding))):
        raise ValueError("Expected finite stresses, gradients and rounding bound")
    norm = math.hypot(a, b)
    if norm == 0:
        # All viscosities give zero stress on a zero strain field.
        nu = None
        fitted_n = fitted_s = 0.0
    else:
        magnitude = max(0.0, -a / norm * normal + b / norm * shear)
        nu = magnitude / norm
        fitted_n, fitted_s = -a * nu, b * nu
    residual = math.hypot(normal - fitted_n, shear - fitted_s)
    target = math.hypot(normal, shear)

    def resolved(value, bound):
        # Floating point differences can move an exact tie by several ulps.
        return abs(value) > bound and not math.isclose(abs(value), bound, rel_tol=1e-12)

    shear_nu = shear / b if resolved(b, rounding) else None

    def wrong_sign(observed, gradient):
        if not resolved(observed, STRESS_HALF_STEP) or not resolved(gradient, rounding):
            return None
        return (observed > 0) != (gradient > 0)

    return dict(
        a_s_inv=a,
        b_s_inv=b,
        gradient_rounding_s_inv=rounding,
        normal_pa=normal,
        shear_pa=shear,
        best_nu_m2_s=nu,
        best_normal_pa=fitted_n,
        best_shear_pa=fitted_s,
        normal_residual_pa=normal - fitted_n,
        shear_residual_pa=shear - fitted_s,
        residual_pa=residual,
        residual_fraction=residual / target if target else None,
        shear_nu_m2_s=shear_nu,
        shear_fit_normal_pa=-a * shear_nu if shear_nu is not None else None,
        normal_wrong_sign=wrong_sign(normal, -a),
        shear_wrong_sign=wrong_sign(shear, b),
    )


def _summary(cases):
    """Report centered values with ranges over every x/y stencil pair."""
    centered = next(c for c in cases if c["x_stencil"] == c["y_stencil"] == "centered")
    result = dict(centered, stencils=len(cases))
    for key in ("a_s_inv", "b_s_inv", "residual_pa"):
        result[f"min_{key}"] = min(c[key] for c in cases)
        result[f"max_{key}"] = max(c[key] for c in cases)
    for key in ("normal_wrong_sign", "shear_wrong_sign"):
        result[f"all_{key}"] = all(c[key] is True for c in cases)
    return result


def rows(profiles, *, stencils=False):
    """Vary x and y stencils independently. Never differentiate across the lip."""
    xs = sorted(x for x in profiles if x > 0)
    if len(xs) < 3 or not all(map(math.isfinite, xs)):
        raise ValueError("Expected at least three downstream stations")
    ys = tuple(p.y for p in profiles[xs[0]])
    if (
        len(ys) < 3
        or not all(map(math.isfinite, ys))
        or any(y >= z for y, z in pairwise(ys))
        or any(tuple(p.y for p in profiles[x]) != ys for x in xs[1:])
    ):
        raise ValueError("Expected common increasing downstream heights")
    for i, x in enumerate(xs[1:-1], 1):
        for j, point in enumerate(profiles[x][1:-1], 1):
            dx = derivatives(xs, tuple(profiles[k][j] for k in xs), i)
            dy = derivatives(ys, profiles[x], j)
            normal = (point.uu - point.vv) / 2
            cases = []
            for (sx, gx), (sy, gy) in product(dx.items(), dy.items()):
                values = fit(
                    normal,
                    -point.uv,
                    gx.du - gy.dv,
                    gy.du + gx.dv,
                    gx.rounding + gy.rounding,
                )
                cases.append(
                    dict(
                        x=x,
                        y=point.y,
                        u_m_s=point.u,
                        v_m_s=point.v,
                        x_stencil=sx,
                        y_stencil=sy,
                        divergence_s_inv=gx.du + gy.dv,
                        **values,
                    )
                )
            if stencils:
                yield from cases
            else:
                yield _summary(cases)


def main():
    parser = argparse.ArgumentParser(
        description=__doc__,
        allow_abbrev=False,
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    parser.add_argument("reference", type=Path)
    parser.add_argument(
        "--stencils",
        action="store_true",
        help="Emit every stencil pair instead of the centered summary",
    )
    args = parser.parse_args()
    try:
        data = list(rows(backstep_growth.load(args.reference), stencils=args.stencils))
    except (ValueError, OSError, ArithmeticError) as exc:
        parser.error(str(exc))
    writer = csv.DictWriter(sys.stdout, fieldnames=data[0].keys(), lineterminator="\n")
    writer.writeheader()
    writer.writerows(data)


if __name__ == "__main__":
    main()
