"""Measure early shear-layer growth from pinned parallel-wall 2DBFS profiles.

Sample U/Uref and downward shear −rho u'v' at matching heights with H = 1 m,
rho = 1 kg/m³ and Uref = 1 m/s. Use the measured heights from 0.10 to
2 H downstream. At the lip the first available measurement is 1.10 H.
Crossing positions and widths use fixed fractions of Uref. Integrals retain
the actual height spacing. Blank fields indicate unavailable or ambiguous
values. The independent CFL3D SSTm profiles lack V and cover only 1, 4 and 6 H.
"""

import argparse
import csv
from hashlib import sha256
from itertools import pairwise
import math
from pathlib import Path
import sys

import backstep_cfl3d
from backstep_compare import sampler
import backstep_reference
import backstep_wake

STATIONS = (0, 1, 1.5, 2, 2.5, 3, 4, 5, 5.5, 6)
UPPER = (1.1, 1.15, 1.2, 1.3, 1.4, 1.5, 1.7, 2.0)
HEIGHTS = backstep_wake.HEIGHTS + UPPER
HEADER = "LR Y/H U/Ur V/Ur uu vv uv uuu uvv vuu vvv".split()


def _parallel(data, benchmark):
    """Table C.5 stations 4 through 13. Read actual measurements only."""
    lines = iter(data.decode("ascii").splitlines())
    result = {}
    for station, x in enumerate(STATIONS, 4):
        heading = next(
            (
                line
                for line in lines
                if "CASE R.ST0" in line
                and line.split()[-2:] == ["Station=", str(station)]
            ),
            None,
        )
        if (
            heading is None
            or next(lines, "").split()[:2] != ["X/H=", f"{x:.1f}"]
            or "alpha=0 deg." not in next(lines, "")
        ):
            raise ValueError(f"Expected parallel-wall station at x/H={x}")
        header = next(
            (
                line
                for line in lines
                if line.strip().startswith("LR") or "Station=" in line
            ),
            "",
        )
        if header.split() != HEADER:
            raise ValueError(f"Missing profile header at x/H={x}")
        points = []
        heights = UPPER if x == 0 else HEIGHTS
        for number, expected in enumerate(heights, 13 if x == 0 else 2):
            values = tuple(map(float, next(lines, "").split()))
            if len(values) != 11 or not all(map(math.isfinite, values)):
                raise ValueError(f"Invalid profile at x/H={x}, row {number}")
            index, y, u, v, uu, vv, uv, *third = values
            if index != number or y != expected or min(uu, vv) < 0 or uv * uv > uu * vv:
                raise ValueError(f"Invalid height or moments at x/H={x}, row {number}")
            points.append(
                backstep_reference.ProfilePoint(
                    y,
                    u,
                    v,
                    uu / 1000,
                    vv / 1000,
                    uv / 1000,
                    *(t / 10000 for t in third),
                )
            )
        profile = tuple(points)
        if x in benchmark.profiles and profile != benchmark.profiles[x][: len(points)]:
            raise ValueError(f"Original and benchmark profiles differ at x/H={x}")
        result[x] = profile
    return result


def load(directory):
    """Read and authenticate the same local input set as backstep_wake."""
    directory = Path(directory).resolve(strict=True)
    benchmark = backstep_reference.load(directory)
    path = (directory / backstep_wake.FILE).resolve(strict=True)
    if not path.is_relative_to(directory) or not path.is_file():
        raise ValueError(f"Expected a local regular file for {backstep_wake.FILE}")
    with path.open("rb") as stream:
        data = stream.read(backstep_wake.LIMIT + 1)
    if sha256(data).hexdigest() != backstep_wake.DIGEST:
        raise ValueError(
            f"{backstep_wake.FILE} differs from the pinned experiment (SHA-256)"
        )
    return _parallel(data, benchmark)


def measured(profile):
    """Translate normalized signed covariance to downward stress at unit density."""
    return tuple((p.y, p.u, p.v, -p.uv) for p in profile)


def cfl3d(directory, reference):
    """Match the experimental knots at shared stations, retaining missing V."""
    model = backstep_cfl3d.load(directory)
    result = {}
    for x, profile in reference.items():
        if x in model.u and x in model.uv:
            velocity = sampler(model.u[x])
            covariance = sampler(model.uv[x])
            result[x] = tuple(
                (p.y, velocity(p.y), None, -covariance(p.y)) for p in profile
            )
    return result


def _crossing(curve, level):
    """One rising crossing from the slow side toward the outer flow.

    An exact endpoint counts if approached from the correct direction.
    A plateau on the threshold, a downward crossing or a tangency makes
    placement ambiguous. Reject these instead of picking a layer branch.
    """
    height = None
    for (lo, left), (hi, right) in pairwise(curve):
        if right <= level <= left:
            return None
        if level == left:
            height = lo
        elif level == right:
            height = hi
        elif left < level < right:
            height = lo + (hi - lo) * (level - left) / (right - left)
    return height


def _positive_shear(curve):
    """Integrate the positive part and its first moment, splitting at zero."""
    areas, moments = [], []
    for (lo, left), (hi, right) in pairwise(curve):
        if max(left, right) <= 0:
            continue
        if left < 0:
            lo += (hi - lo) * (-left) / (right - left)
            left = 0.0
        elif right < 0:
            hi = lo + (hi - lo) * left / (left - right)
            right = 0.0
        areas.append((hi - lo) * (left + right) / 2)
        moments.append((hi - lo) * ((2 * lo + hi) * left + (lo + 2 * hi) * right) / 6)
    area = math.fsum(areas)
    return area, math.fsum(moments) / area if area > 0 else None


def metrics(points):
    """Compare (y/H, U, V, shear_pa) using piecewise linear interpolation.

    V must be present everywhere or unavailable everywhere. At y/H=1, the
    advective term is −rho U V. Its sum with turbulent shear excludes
    molecular transport. A tie has no unique peak height. The signed stress
    integral includes negative patches. Its positive part locates the
    centroid of downward shear without cancellation from opposite transfer.
    """
    points = tuple(points)
    if len(points) < 2 or any(len(p) != 4 for p in points):
        raise ValueError("Expected at least two (y, U, V, shear) samples")
    ys, speeds, vertical, stresses = zip(*points, strict=True)
    has_v = vertical[0] is not None
    if any((v is not None) != has_v for v in vertical):
        raise ValueError("Partial vertical velocity profile")
    numeric = (ys, speeds, stresses, vertical) if has_v else (ys, speeds, stresses)
    if not all(
        type(x) in (float, int) and math.isfinite(x)
        for column in numeric
        for x in column
    ) or any(a >= b for a, b in pairwise(ys)):
        raise ValueError("Expected finite samples at increasing heights")
    u = tuple(zip(ys, speeds, strict=True))
    shear = tuple(zip(ys, stresses, strict=True))
    lower, mid, upper = (_crossing(u, level) for level in (0.2, 0.5, 0.7))
    width = None if None in (lower, mid, upper) else upper - lower
    peak = max(stresses)
    integral = math.fsum(
        (hi - lo) * (left + right) / 2 for (lo, left), (hi, right) in pairwise(shear)
    )
    positive, centroid = _positive_shear(shear)
    lip_u = lip_v = lip_shear = advection = total = None
    if ys[0] <= 1 <= ys[-1]:
        lip_u = sampler(u)(1)
        lip_shear = sampler(shear)(1)
        if has_v:
            lip_v = sampler(tuple(zip(ys, vertical, strict=True)))(1)
            advection = -lip_u * lip_v
            total = advection + lip_shear
    result = dict(
        y20_h=lower,
        y50_h=mid,
        y70_h=upper,
        width_h=width,
        peak_shear_pa=peak if peak > 0 else None,
        peak_y_h=ys[stresses.index(peak)]
        if peak > 0 and stresses.count(peak) == 1
        else None,
        shear_integral_pa_h=integral,
        positive_shear_integral_pa_h=positive,
        shear_centroid_h=centroid,
        lip_u_m_s=lip_u,
        lip_v_m_s=lip_v,
        lip_shear_pa=lip_shear,
        lip_advection_pa=advection,
        lip_total_pa=total,
    )
    if not all(v is None or math.isfinite(v) for v in result.values()):
        raise ValueError("Nonfinite shear-layer metric")
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("reference", type=Path)
    parser.add_argument("--cfl3d", type=Path)
    args = parser.parse_args()
    try:
        reference = load(args.reference)
        sources = {"measured": {x: measured(p) for x, p in reference.items()}}
        if args.cfl3d:
            sources["cfl3d"] = cfl3d(args.cfl3d, reference)
        rows = [
            dict(
                source=source,
                x=x,
                y0=points[0][0],
                y1=points[-1][0],
                samples=len(points),
                **metrics(points),
            )
            for source, profiles in sources.items()
            for x, points in profiles.items()
        ]
    except (OSError, ValueError, ArithmeticError) as exc:
        parser.error(str(exc))
    writer = csv.DictWriter(sys.stdout, fieldnames=rows[0].keys(), lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)


if __name__ == "__main__":
    main()
