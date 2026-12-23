"""Compare the zero-k controls in voxel_sst_plate with the Blasius solution."""

import argparse
import csv
from functools import lru_cache
from math import isfinite, sqrt
from pathlib import Path

import plate_compare


def _advance(state, step):
    """RK4 for f''' = -f f''/2 with streamwise velocity f'."""

    def slope(values):
        f, u, s = values
        return u, s, -0.5 * f * s

    def stage(scale, rates):
        return tuple(v + step * scale * r for v, r in zip(state, rates, strict=True))

    a = slope(state)
    b = slope(stage(0.5, a))
    c = slope(stage(0.5, b))
    d = slope(stage(1, c))
    return stage(
        1, [(w + 2 * x + 2 * y + z) / 6 for w, x, y, z in zip(a, b, c, d, strict=True)]
    )


@lru_cache
def _curve():
    # First solve with f''(0)=1. If g is that solution, a*g(a*η)
    # solves the same equation with asymptotic velocity a²*g'(∞).
    steps = 4096
    h = 12.0 / steps
    curve = [(0.0, 0.0, 1.0)]
    for _ in range(steps):
        curve.append(_advance(curve[-1], h))
    scale = 1.0 / sqrt(curve[-1][1])
    return h, scale, curve


def blasius(eta):
    """Return f, f', f'' in the convention η=y√(U∞/νx), for 0 ≤ η ≤ 12."""
    if not 0 <= eta <= 12:
        raise ValueError("Outside the computed similarity profile")
    h, a, curve = _curve()
    i = int(eta * a / h)
    f, u, s = _advance(curve[i], eta * a - i * h)
    return a * f, a**2 * u, a**3 * s


def _error(samples):
    if not samples:
        raise ValueError("Grid has no samples in comparison region")
    squared = sum((q - ref) ** 2 for q, ref in samples)
    norm = sum(ref**2 for _, ref in samples)
    if not isfinite(squared) or norm <= 0:
        raise ValueError("Invalid comparison")
    return 100 * sqrt(squared / norm)


def comparison(run):
    """Return one record per snapshot. Exclude entrance and outlet quarters."""
    c = run.config
    if c["k_inf"] != 0.0 or c["lid"]:
        raise ValueError("Blasius control needs zero incoming k and an open top")
    nx = c["nx"]
    h = c["height"] / c["ny"]
    re = c["re_l"]
    result = []
    shear = blasius(0.0)[2]
    for sample in run.samples:
        s = sample.stats
        if any(s[k] != 0.0 for k in ("k_before", "k_after", "produced", "uncapped")):
            raise ValueError("Nonzero turbulence in laminar control")
        cf, velocity = [], []
        for i, col in enumerate(sample.columns):
            x = (i + 0.5) / nx
            if not 0.25 <= x <= 0.75:
                continue
            cf.append((4 * col[0].u / (re * h), 2 * shear / sqrt(re * x)))
            step = h * sqrt(re / x)
            for j, cell in enumerate(col):
                if (j + 1) * step > 5:
                    break
                # Average f' using the exact antiderivative at slab faces.
                mean = (blasius((j + 1) * step)[0] - blasius(j * step)[0]) / step
                velocity.append((cell.u, mean))
        result.append(
            dict(
                case=run.case,
                nx=nx,
                ny=c["ny"],
                time=s["time"],
                stations=len(cf),
                slabs=len(velocity),
                cf_relative_pct=_error(cf),
                u_relative_pct=_error(velocity),
                cf_bias_pct=100 * (sum(q for q, _ in cf) / sum(r for _, r in cf) - 1),
            )
        )
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("cases", type=Path, nargs="+")
    parser.add_argument("--samples", type=int)
    args = parser.parse_args()
    rows = [
        r
        for path in args.cases
        for r in comparison(plate_compare.read(path, args.samples))
    ]
    with args.output.open("w", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=rows[0])
        writer.writeheader()
        writer.writerows(rows)


if __name__ == "__main__":
    main()
