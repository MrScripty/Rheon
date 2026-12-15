"""Lower bounds on the error from stress orientation at measured 2DBFS knots.

Compare linear and QCR2000 directions in the plane N=(uu−vv)/2, S=−uv.
Use the published Ccr1=0.3 throughout. At each point, the distance to
each ray allows any nonnegative eddy viscosity. It is a lower bound on
the stress error for these gradients. Neither viscosity nor stress
magnitude is predicted here. H=1 m, Uref=1 m/s, density=1 kg/m³, velocity
gradients in 1/s. Only in-plane velocity gradients are available.

Default gradients use the centered nonuniform quadratic stencil. Holdout
omits the entire target station's velocity profile. Differentiate a linear
interpolant between bracketing stations in x, and interpolate their y
derivatives to the target. Only its coordinates and observed stresses are
used for scoring. Holdout U,V columns also come from the interpolant.

Use --stencils to inspect every x/y combination. Otherwise the ranges use
one-sided and wider derivatives where available. Holdout varies both ends
of the bracket independently by up to one station. Stencil sensitivity
excludes experimental uncertainty.

Reference https://tmbwg.github.io/turbmodels/spalart.html#qcr2000
"""

import argparse
import csv
from itertools import groupby, pairwise, product
import math
from pathlib import Path
import sys

from backstep_anisotropy import derivatives
import backstep_growth


CCR1 = 0.3


def directions(ux, uy, vx, vy):
    """Return linear and QCR2000 (N,S) per unit viscosity at unit density."""
    norm = math.hypot(ux, uy, vx, vy)
    if not math.isfinite(norm):
        raise ValueError("Expected finite velocity gradients")
    a = ux - vy
    b = uy + vx
    # Oxy=(Uy−Vx)/||G||. Both the isotropic stress and the trace correction
    # commute with O. For E=G+Gᵀ−(2/3)tr(G)I the half diagonal difference
    # and xy entry of OE−EO are 2 Oxy B and −2 Oxy A respectively.
    change = 2 * CCR1 * ((uy - vx) / norm) if norm else 0.0
    return (-a, b), (-a + change * b, b + change * a)


def lower_bound(normal, shear, direction):
    """Shortest distance to the ray with nonnegative magnitude."""
    n, s = direction
    length = math.hypot(n, s)
    if not all(map(math.isfinite, (normal, shear, length))):
        raise ValueError("Expected finite stress and direction")
    if length == 0:
        return math.hypot(normal, shear)
    n, s = n / length, s / length
    if n * normal + s * shear <= 0:
        return math.hypot(normal, shear)
    return abs(n * shear - s * normal)


def _case(x, point, u, v, sx, sy, ux, uy, vx, vy, holdout):
    normal = (point.uu - point.vv) / 2
    shear = -point.uv
    target = math.hypot(normal, shear)
    row = dict(
        x=x,
        y=point.y,
        holdout=holdout,
        x_stencil=sx,
        y_stencil=sy,
        u_m_s=u,
        v_m_s=v,
        ux=ux,
        uy=uy,
        vx=vx,
        vy=vy,
        normal_pa=normal,
        shear_pa=shear,
    )
    for name, axis in zip(
        ("linear", "quadratic"), directions(ux, uy, vx, vy), strict=True
    ):
        error = lower_bound(normal, shear, axis)
        row[f"{name}_normal_s_inv"], row[f"{name}_shear_s_inv"] = axis
        row[f"{name}_bound_pa"] = error
        row[f"{name}_bound_fraction"] = error / target if target else None
    return row


def _local(profiles, xs, ys, i, j):
    x = xs[i]
    point = profiles[x][j]
    dx = derivatives(xs, tuple(profiles[k][j] for k in xs), i)
    dy = derivatives(ys, profiles[x], j)
    for (sx, gx), (sy, gy) in product(dx.items(), dy.items()):
        yield _case(
            x, point, point.u, point.v, sx, sy, gx.du, gy.du, gx.dv, gy.dv, False
        )


def _holdout(profiles, xs, ys, i, j):
    x = xs[i]
    for left, right, sx in (
        (i - 1, i + 1, "bracket"),
        (i - 2, i + 1, "wider_left"),
        (i - 1, i + 2, "wider_right"),
        (i - 2, i + 2, "wider_both"),
    ):
        if left < 0 or right >= len(xs):
            continue
        lo, hi = xs[left], xs[right]
        a, b = profiles[lo], profiles[hi]
        width = hi - lo
        weight = (x - lo) / width

        def mix(p, q):
            return (1 - weight) * p + weight * q

        u, v = mix(a[j].u, b[j].u), mix(a[j].v, b[j].v)
        ux, vx = (b[j].u - a[j].u) / width, (b[j].v - a[j].v) / width
        dy = derivatives(ys, b, j)
        for sy, low in derivatives(ys, a, j).items():
            uy, vy = mix(low.du, dy[sy].du), mix(low.dv, dy[sy].dv)
            yield _case(x, profiles[x][j], u, v, sx, sy, ux, uy, vx, vy, True)


def _summary(cases):
    base = "bracket" if cases[0]["holdout"] else "centered"
    point = next(
        c for c in cases if c["x_stencil"] == base and c["y_stencil"] == "centered"
    )
    row = dict(point, stencils=len(cases))
    for model, other in (("linear", "quadratic"), ("quadratic", "linear")):
        key = f"{model}_bound_pa"
        row[f"min_{key}"] = min(c[key] for c in cases)
        row[f"max_{key}"] = max(c[key] for c in cases)
        row[f"{model}_wins"] = sum(c[key] < c[f"{other}_bound_pa"] for c in cases)
    return row


def rows(profiles, *, stencils=False, holdout=False):
    """Use the same interior knots and default derivatives as backstep_anisotropy."""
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
    stencil = _holdout if holdout else _local
    for i in range(1, len(xs) - 1):
        for j in range(1, len(ys) - 1):
            cases = stencil(profiles, xs, ys, i, j)
            if stencils:
                yield from cases
            else:
                yield _summary(list(cases))


def _score(x, points):
    """Pool squared distances over knots without weighting by stencil count."""
    norm = math.hypot(*(math.hypot(p["normal_pa"], p["shear_pa"]) for p in points))
    row = dict(
        x=x,
        holdout=points[0]["holdout"],
        knots=len(points),
        stencil_pairs=sum(p["stencils"] for p in points),
    )
    for model, other in (("linear", "quadratic"), ("quadratic", "linear")):
        for prefix in ("", "min_", "max_"):
            key = f"{prefix}{model}_bound"
            distance = math.hypot(*(p[f"{key}_pa"] for p in points))
            row[f"{key}_fraction"] = distance / norm if norm else None
        row[f"{model}_wins"] = sum(
            p[f"{model}_bound_pa"] < p[f"{other}_bound_pa"] for p in points
        )
        row[f"{model}_wins_all_stencils"] = sum(
            p[f"{model}_wins"] == p["stencils"] for p in points
        )
    return row


def stations(profiles, *, holdout=False):
    """Station-specific bounds followed by the total over all knots."""
    points = list(rows(profiles, holdout=holdout))
    for x, group in groupby(points, key=lambda p: p["x"]):
        yield _score(x, list(group))
    yield _score("all", points)


def main():
    parser = argparse.ArgumentParser(
        description=__doc__,
        allow_abbrev=False,
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    parser.add_argument("reference", type=Path)
    parser.add_argument(
        "--holdout",
        action="store_true",
        help="Exclude target station velocities from each gradient",
    )
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--stencils", action="store_true", help="Emit every stencil pair")
    mode.add_argument(
        "--stations",
        action="store_true",
        help="Pool squared errors per station and across all knots",
    )
    args = parser.parse_args()
    try:
        profiles = backstep_growth.load(args.reference)
        if args.stations:
            data = list(stations(profiles, holdout=args.holdout))
        else:
            data = list(rows(profiles, stencils=args.stencils, holdout=args.holdout))
    except (ValueError, OSError, ArithmeticError) as exc:
        parser.error(str(exc))
    writer = csv.DictWriter(sys.stdout, fieldnames=data[0].keys(), lineterminator="\n")
    writer.writeheader()
    writer.writerows(data)


if __name__ == "__main__":
    main()
