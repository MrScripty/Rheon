"""Build a staggered inlet from the 2DBFS experiment at x/H = -4.

Set H = 1 m and Uref = 1 m/s. Join measured nodes linearly to one
another and to zero on both walls. An optional knot in either wall gap
changes only the streamwise speed. The unmeasured gaps at the raised
floor and roof are 0.1 H and 0.8 H. Spanwise variance is estimated as
the average of the measured variances. The mixing length is an input
because the experiment supplies no specific dissipation rate.
"""

import argparse
import csv
from itertools import pairwise
from math import ceil, expm1, fsum, inf, isfinite, sqrt
from pathlib import Path
import sys
from typing import NamedTuple

import backstep_reference
from backstep_compare import sampler


class InletRow(NamedTuple):
    """One wet slab. The velocity v_high is at its upper edge."""

    n: int
    j: int
    u: float
    v_high: float
    k: float
    omega: float


def slab_mean(sample, edges):
    """Trapezoidal integration is exact between successive linear knots."""
    integral = fsum((b - a) * (sample(a) + sample(b)) / 2 for a, b in pairwise(edges))
    return integral / (edges[-1] - edges[0])


def speed_knots(points, ledge=None, roof=None):
    """Join measured U to no slip, with optional knots in the wall gaps.

    Each knot gives distance from the wall and speed as fractions of
    the distance and speed of the adjacent measurement.
    """
    if not points:
        raise ValueError("Missing measured inlet at x/H = -4")

    def extra(wall, point, knot):
        if knot is None:
            return []
        t, fraction = knot
        if not (0 < t < 1 and 0 <= fraction <= 1):
            raise ValueError(
                "Expected a gap knot with 0 < distance < 1 and 0 <= speed <= 1"
            )
        return [(wall + t * (point.y - wall), fraction * point.u)]

    return [
        (1.0, 0.0),
        *extra(1.0, points[0], ledge),
        *((p.y, p.u) for p in points),
        *extra(9.0, points[-1], roof),
        (9.0, 0.0),
    ]


def inlet(reference, n, length, *, ledge=None, roof=None):
    """Conserve the depth integrals of U and k on the whole inlet."""
    if type(n) is not int or not 1 <= n <= 28:
        raise ValueError("Expected 1 to 28 Y cells per H")
    return slabs(
        reference, n, length, [j / n for j in range(9 * n + 1)], ledge=ledge, roof=roof
    )


def slabs(reference, n, length, faces, *, ledge=None, roof=None, first_wet=None):
    if not 0 < length <= 1:
        raise ValueError("Expected mixing length in (0, 1] H")
    points = reference.profiles.get(-4)
    if not points:
        raise ValueError("Missing measured inlet at x/H = -4")
    if any(p.u < 0 or p.uu < 0 or p.vv < 0 for p in points):
        raise ValueError("Negative inlet velocity or variance")

    def field(get_value):
        return sampler([(1.0, 0.0), *((p.y, get_value(p)) for p in points), (9.0, 0.0)])

    knots = speed_knots(points, ledge, roof)
    u = sampler(knots)
    v = field(lambda p: p.v)
    k = field(lambda p: 0.75 * (p.uu + p.vv))
    rows = []
    start = n if first_wet is None else first_wet
    for j in range(start, start + 8 * n):
        low, high = faces[j], faces[j + 1]
        edges = [low, *(p.y for p in points if low < p.y < high), high]
        speed = slab_mean(u, [low, *(y for y, _ in knots if low < y < high), high])
        energy = slab_mean(k, edges)
        omega = sqrt(energy) / (0.09**0.25 * length)
        row = InletRow(n, j, speed, v(high), energy, omega)
        if not all(map(isfinite, row)) or omega <= 0:
            raise ValueError(f"Invalid inlet state at j={j}")
        rows.append(row)
    if not any(row.u > 0 for row in rows):
        raise ValueError("Inlet needs a positive volume flux")
    return rows


def graded_inlet(
    reference,
    n,
    length,
    grading,
    *,
    ledge=None,
    roof=None,
    below_layers=None,
    max_below_dy=None,
):
    """Resolve the floor, the lip on both sides and the roof separately.

    At zero grading this yields the same wet rows as the uniform driver.
    The lower metre supplies downstream initial data only. Select its initial
    layer count independently, then split wide panels without moving any
    original faces. The wet inlet always has 8*n panels from y=1 to y=9.
    """
    if type(n) is not int or not 2 <= n <= 28:
        raise ValueError("Expected 2 to 28 Y cells per H")
    if not 0 <= grading <= 8:
        raise ValueError("Expected grading between 0 and 8")
    below = n if below_layers is None else below_layers
    limit = 256 - 8 * n
    if type(below) is not int or not 1 <= below <= limit:
        raise ValueError(f"Expected 1 to {limit} layers below the step")
    if max_below_dy is not None and (
        type(max_below_dy) not in (int, float) or not 0 < max_below_dy < inf
    ):
        raise ValueError("Expected finite positive maximum spacing below the step")

    def position(j, count):
        if grading == 0:
            return j / count
        t = min(j, count - j) / count
        d = 0.5 * expm1(2 * grading * t) / expm1(grading)
        return d if 2 * j <= count else 1.0 - d

    faces = [0.0]
    spare = limit - below
    for j in range(1, below + 1):
        a, b = faces[-1], position(j, below)
        if max_below_dy is not None and b - a > max_below_dy:
            ratio = (b - a) / max_below_dy
            # Bound the split before rounding or allocating, even for tiny DY.
            if ratio > spare + 1:
                raise ValueError("Grid exceeds 256 Y layers")
            count = ceil(ratio)
            spare -= count - 1
            faces.extend(a + (b - a) * i / count for i in range(1, count))
        faces.append(b)
    first_wet = len(faces) - 1
    if grading == 0:
        faces.extend(j / n for j in range(n + 1, 9 * n + 1))
    else:
        faces.extend(1 + 8 * position(j, 8 * n) for j in range(1, 8 * n + 1))
    if any(b <= a for a, b in pairwise(faces)):
        raise ValueError("Grading must produce distinct Y faces")
    rows = [InletRow(n, j, 0.0, 0.0, 1e-6, 10.0) for j in range(first_wet)]
    rows.extend(
        slabs(reference, n, length, faces, ledge=ledge, roof=roof, first_wet=first_wet)
    )
    return [(r.j, faces[r.j], faces[r.j + 1], *r[2:]) for r in rows]


def moments(points, panels, ledge=None, roof=None):
    """Compare a linear interpolant and its panel means over the wet inlet.

    Use unit density, span and reference speed. Each panel supplies
    (height, U, k, omega) for the actual inlet. All integrals include
    both boundary layers. Cf estimates use the slope into the fluid.
    """
    knots = speed_knots(points, ledge, roof)
    volume = fsum((b - a) * (u + v) / 2 for (a, u), (b, v) in pairwise(knots))
    momentum = fsum(
        (b - a) * (u * u + u * v + v * v) / 3 for (a, u), (b, v) in pairwise(knots)
    )
    flux = fsum(h * u for h, u, _, _ in panels)
    face_momentum = fsum(h * u**2 for h, u, _, _ in panels)
    if not (
        abs(volume - flux) < 1e-12 * max(1, volume)
        and face_momentum <= momentum + 1e-12 * max(1, momentum)
    ):
        raise ValueError("Inconsistent inlet mass or momentum integral")

    def friction(distance, speed):
        return 2 * speed / (backstep_reference.RE_H * distance)

    result = dict(
        volume_m3_s=flux,
        mass_kg_s=flux,
        momentum_x_n=face_momentum,
        displacement_m=fsum(h * (1 - u) for h, u, _, _ in panels),
        momentum_thickness_m=fsum(h * u * (1 - u) for h, u, _, _ in panels),
        turbulent_energy_w=fsum(h * u * k for h, u, k, _ in panels),
        omega_m3_s2=fsum(h * u * omega for h, u, _, omega in panels),
        profile_volume_m3_s=volume,
        profile_momentum_x_n=momentum,
        profile_displacement_m=8 - volume,
        profile_momentum_thickness_m=volume - momentum,
        profile_ledge_cf=friction(knots[1][0] - 1, knots[1][1]),
        profile_roof_cf=friction(9 - knots[-2][0], knots[-2][1]),
        panel_ledge_cf=friction(0.5 * panels[0][0], panels[0][1]),
        panel_roof_cf=friction(0.5 * panels[-1][0], panels[-1][1]),
    )
    if not all(map(isfinite, result.values())):
        raise ValueError("Nonfinite inlet integral")
    return result


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "directory", type=Path, help="Pinned 2DBFS measurement directory"
    )
    parser.add_argument("n", type=int, metavar="N_Y_PER_H")
    parser.add_argument(
        "length", type=float, metavar="LENGTH", help="Mixing length in H"
    )
    parser.add_argument(
        "--grading",
        type=float,
        help="Output full-height layered CSV with symmetric exponential grading",
    )
    parser.add_argument(
        "--below-layers",
        type=int,
        metavar="N",
        help="Initial layers below y/H=1 with --grading (default N_Y_PER_H)",
    )
    parser.add_argument(
        "--max-below-dy",
        type=float,
        metavar="DY",
        help="Split layers below y/H=1 into equal pieces of at most DY H with --grading",
    )
    for wall in ("ledge", "roof"):
        parser.add_argument(
            f"--{wall}",
            nargs=2,
            type=float,
            metavar=("T", "F"),
            help=f"Insert U knot in {wall} gap, normalized wall distance T and speed fraction F",
        )
    parser.add_argument(
        "--moments",
        "--m",  # Preserve the previously unambiguous abbreviation.
        action="store_true",
        help="Report continuum and discrete inlet integrals at unit density and span instead of the profile",
    )
    args = parser.parse_args(argv)
    if args.grading is None and (
        args.below_layers is not None or args.max_below_dy is not None
    ):
        parser.error("--below-layers and --max-below-dy require --grading")
    gaps = dict(ledge=args.ledge, roof=args.roof)
    try:
        ref = backstep_reference.load(args.directory)
        if args.grading is None:
            rows = inlet(ref, args.n, args.length, **gaps)
            header = InletRow._fields
            if args.moments:
                panels = [(1 / args.n, row.u, row.k, row.omega) for row in rows]
        else:
            rows = graded_inlet(
                ref,
                args.n,
                args.length,
                args.grading,
                **gaps,
                below_layers=args.below_layers,
                max_below_dy=args.max_below_dy,
            )
            header = "j,y_low,y_high,u,v_high,k,omega".split(",")
            if args.moments:
                panels = [
                    (hi - lo, u, k, w) for _, lo, hi, u, _, k, w in rows if lo >= 1
                ]
        if args.moments:
            record = moments(ref.profiles[-4], panels, **gaps)
            header, rows = record.keys(), [record.values()]
    except (OSError, ValueError, ArithmeticError) as error:
        parser.error(str(error))
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow(header)
    writer.writerows(rows)


if __name__ == "__main__":
    main()
