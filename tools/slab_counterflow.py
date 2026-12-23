"""Check transmission of spanwise shear through a periodic slab.

    OPENBLAS_NUM_THREADS=1 python3 -B tools/slab_counterflow.py > counterflow.csv

Freeze a solenoidal X velocity U(y) and advance w(x,y) on disjoint cell
averages in a periodic unit square. There is no Z dependence. One unit of
span is implicit. Singular values use the physical velocity mass norm.
The matrix models only the spanwise transport substep, without pressure,
diffusion or solids. Widths in the matrix are in fine grid units.
"""

import csv
import math
import sys

import numpy as np

import periodic_shear_modes as ring


def mesh(n):
    """Expose a coarse degree of freedom to both fine strips it spans."""
    width = ring.line(n)
    columns = (n / width).astype(int)
    first = np.cumsum(columns) - columns
    strips = first + np.arange(n)[:, None] // width.astype(int)
    return strips, np.repeat(width, columns)


def generator(normal, method):
    """Sum signed momentum rates strip by strip before scaling by mass."""
    n = len(normal)
    index, spans = mesh(n)
    widths = ring.line(n)
    line = ring.generator(n, method) * np.sqrt(np.outer(widths, widths))
    rate = np.zeros((len(spans), len(spans)))
    # The spanwise component shares a fine row with its normal rate.
    # Its only transverse shift is a quarter of a coarse cell in Y.
    fraction = {"centered": 0., "affine": 1/3, "skew": 74/164, "cycle": .5}[method]
    for j, speed in enumerate(normal):
        ids = index[j]
        rate[np.ix_(ids, ids)] += speed * line
        for coarse, sign in ((n//8-1, -1), (5*n//8, 1)):
            # Apply a centred Y slope to each half-tile exchange. In
            # momentum coordinates the transpose has identical units.
            outer, inner = ids[coarse], ids[coarse-sign]
            slope = sign*speed*fraction*(-1 if j % 2 == 0 else 1)/8
            for offset in (-2, 2):
                other = index[(j+offset) % n, coarse]
                value = math.copysign(1., offset) * slope
                rate[outer, other] += value
                rate[inner, other] -= value
                if method != "affine":
                    rate[other, outer] -= value
                    rate[other, inner] += value
    # Areas are spans². Evolve sqrt(area) times the velocity.
    return rate / np.outer(spans, spans)


def speeds(n, case):
    if case == "alternating":
        return np.tile([1., -1.], n//2)
    if case == "smooth":
        # Exact fine-face averages. Place a zero inside a coarse tile.
        return np.sinc(1/n)*np.sin(math.tau*(np.arange(n)-.5)/n)
    raise ValueError(case)


def measure(n, case, method):
    normal = speeds(n, case)
    a = generator(normal, method)
    _, spans = mesh(n)
    unscaled = a * np.outer(spans, spans)
    if max(np.max(abs(unscaled.sum(axis=k))) for k in (0, 1)) > 5e-14:
        raise ValueError("Lost a constant or net momentum")
    # At fine Courant 1/2 the row sum already bounds the spectral
    # radius of the skew operator. Also measure the actual step gain.
    dt = .5 / max(abs(normal))
    step = ring.advance(a, dt)
    return dict(n=n, case=case, method=method,
                symmetric_defect=float(np.max(abs(a+a.T))),
                scaled_row_bound=float(dt*max(abs(a).sum(axis=1))),
                gain=float(np.linalg.norm(step, 2)))


def main():
    rows = [measure(n, case, method) for n in (16, 24, 32)
            for case in ("smooth", "alternating") for method in ring.METHODS]
    writer = csv.DictWriter(sys.stdout, list(rows[0]), lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)


if __name__ == "__main__":
    main()
