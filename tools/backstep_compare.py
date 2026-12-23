"""Compare the TMR 2DBFS CFL3D example with the Driver–Seegmiller experiment.

Run with the two local reference directories. Output is a CSV table of
dimensionless discrepancies. The bundled comparison does not run Rheon.
"""

import argparse
from bisect import bisect_left, bisect_right
import csv
from itertools import pairwise
import math
from pathlib import Path
import sys

import backstep_reference as experiment


def sampler(points, *, wall=False):
    """Interpolate within one side of a wall, retaining both block traces."""
    x, values = zip(*points, strict=True)
    if not all(map(math.isfinite, (*x, *values))) or any(
        a > b or (a == b and not wall) for a, b in pairwise(x)
    ):
        raise ValueError("Expected finite ordered samples")

    def sample(q):
        if not x[0] <= q <= x[-1] or (wall and q == 0):
            raise ValueError(f"Uncovered position or step edge at {q}")
        lo, hi = bisect_left(x, q), bisect_right(x, q)
        if lo < hi:
            # Two adjacent CFD blocks can report different pressures at
            # their join. Use both at a tap exactly on this join.
            return math.fsum(values[lo:hi]) / (hi - lo)
        a, b = x[lo - 1], x[lo]
        if wall and a < 0 < b:
            raise ValueError(f"Cannot interpolate across the step at {q}")
        f = (q - a) / (b - a)
        return (1 - f) * values[lo - 1] + f * values[lo]

    return sample


def reattachment(friction):
    """First recovery from the most negative downstream skin friction.

    Return x/H and the bracket width, keeping the small corner eddy
    separate from the strongest reverse flow. Reject flat zero intervals.
    """
    wall = [(x, cf) for x, cf in friction if x > 0]
    if (
        not wall
        or not all(math.isfinite(x) and math.isfinite(v) for x, v in friction)
        or any(a[0] >= b[0] for a, b in pairwise(wall))
    ):
        raise ValueError("Expected ordered finite downstream friction")
    i = min(range(len(wall)), key=lambda j: wall[j][1])
    if wall[i][1] < 0:
        last = i
        for j in range(i + 1, len(wall)):
            x, now = wall[j]
            if now > 0:
                left, prev = wall[last]
                if j - last > 2:
                    raise ValueError("Reattachment is ambiguous on a zero plateau")
                if j - last == 2:
                    return wall[last + 1][0], x - left
                return left - prev * (x - left) / (now - prev), x - left
            if now < 0:
                last = j
    raise ValueError("No negative-to-positive downstream Cf crossing")


def metrics(name, pairs, *, station=None, errors=None):
    """Equal weight per measured point. Use absolute errors near zero."""
    ref, predicted = zip(*pairs, strict=True)
    diff = [p - r for p, r in zip(predicted, ref, strict=True)]
    rms = math.hypot(*diff) / math.sqrt(len(diff))
    peak = max(map(abs, diff))
    return dict(
        quantity=name,
        station=station,
        count=len(diff),
        mean_bias=math.fsum(diff) / len(diff),
        rms=rms,
        peak_abs=peak,
        within_reported_error=None
        if errors is None
        else sum(abs(d) <= e for d, e in zip(diff, errors, strict=True)),
    )


def compare(ref, model):
    """Evaluate lower-wall loads and signed profiles at measured positions."""
    slope = sampler(model.cf, wall=True)
    pressure = sampler(model.cp, wall=True)
    xr, width = reattachment(model.cf)
    rows = [
        metrics(
            "reattachment",
            [(experiment.REATTACHMENT, xr)],
            errors=[experiment.REATTACHMENT_ERROR],
        )
    ]
    rows.append(
        metrics(
            "cf",
            [(r.cf, slope(r.x)) for r in ref.friction],
            errors=[r.error for r in ref.friction],
        )
    )
    # Anchor both sets once at the final bottom tap. Drop this forced
    # zero from the RMS and do not fit a second pressure offset upstream.
    end = ref.bottom[-1]
    offset = pressure(end.x)
    rows.append(
        metrics(
            "delta_cp",
            [
                (r.cp_orig - end.cp_orig, pressure(r.x) - offset)
                for r in ref.bottom[:-1]
            ],
        )
    )
    for x, points in ref.profiles.items():
        for field in ("u", "uv"):
            sample = sampler(getattr(model, field)[x])
            rows.append(
                metrics(
                    field, [(getattr(r, field), sample(r.y)) for r in points], station=x
                )
            )
    return [
        dict(
            r,
            reattachment=xr if i == 0 else None,
            bracket_width=width if i == 0 else None,
        )
        for i, r in enumerate(rows)
    ]


def main():
    import backstep_cfl3d

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("measurements", type=Path)
    parser.add_argument("cfl3d", type=Path)
    args = parser.parse_args()
    try:
        rows = compare(
            experiment.load(args.measurements), backstep_cfl3d.load(args.cfl3d)
        )
    except (OSError, ValueError, ArithmeticError) as exc:
        parser.error(str(exc))
    out = csv.DictWriter(sys.stdout, fieldnames=rows[0].keys(), lineterminator="\n")
    out.writeheader()
    out.writerows(rows)


if __name__ == "__main__":
    main()
