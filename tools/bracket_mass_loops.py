"""Check pressure-sample compatibility after moving blocked wet half volumes.

    python3 -B tools/bracket_mass_loops.py > loops.csv

The sealed cut-bracket.obj is axis aligned in the unit cube. Keep the
physical face apertures and require pressure work to equal the transpose
of integrated flux. On each active link the required pressure-sample
separation, in cells, is the redistributed wet volume divided by A h.
A nonzero circulation around any four-cell square precludes exact response
to a uniform pressure gradient with these masses, regardless of gauge.
"""

import csv
import math
import sys

import numpy as np

from pressure_split import geometry
from pressure_work import SOLID_M3


DENSITIES = (16, 32, 64, 96, 100, 116, 128, 132, 164, 192, 196, 228, 256)
SHIFTS = (-0.25, 0.0, 0.25, 0.5)
AXES = "xyz"


def bracket(n, shift, normal=None):
    """Wet cell or interior face measures as fractions of a complete voxel.

    The two orthogonal arms overlap in a square. Subtract the overlap
    once, including on grid planes coinciding with a wall. Use hundredths
    of a cell for the intersection so a closed face has exactly zero area.
    """
    if n not in DENSITIES or shift not in SHIFTS or normal not in (None, 0, 1, 2):
        raise ValueError("Expected a study density, shift and face axis")

    def interval(d, start, stop):
        offset = int(100 * shift) if d == 0 else 0
        lo, hi = n * start + offset, n * stop + offset
        if d == normal:
            face = 100 * np.arange(1, n)
            weight = 100 * ((face >= lo) & (face <= hi))
        else:
            left = 100 * np.arange(n)
            weight = np.maximum(0, np.minimum(left + 100, hi) - np.maximum(left, lo))
        shape = [1, 1, 1]
        shape[d] = -1
        return weight.reshape(shape)

    x = interval(0, 21, 42)
    y = interval(1, 21, 42)
    footprint = x * interval(1, 21, 79) + interval(0, 21, 79) * y - x * y
    return (1_000_000 - footprint * interval(2, 28, 72)) / 1_000_000


def links(wet, area, axis):
    """Return required spacings in cells and the internal volume moved."""
    cells = np.moveaxis(wet, axis, 0)
    faces = np.moveaxis(area, axis, 0)
    closed = faces == 0
    if np.any(closed[1:] & closed[:-1] & (cells[1:-1] > 0)):
        raise ValueError("No active link for wet cell")
    mass = 0.5 * (cells[1:] + cells[:-1])
    blocked = mass[closed].sum()
    mass[closed] = 0
    # Transfer the missing normal half to the opposite face of that cell.
    # The exterior cube stays sealed and retains its prescribed half.
    mass[1:] += 0.5 * closed[:-1] * cells[1:-1]
    mass[:-1] += 0.5 * closed[1:] * cells[1:-1]
    if np.any((mass > 0) != ~closed):
        raise ValueError("Missing or extraneous velocity mass")
    required = np.divide(mass, faces, out=mass, where=~closed)
    return np.moveaxis(required, 0, axis), blocked


def circulation(lengths, a, b):
    """Bound worst acceleration error under a unit gradient along a.

    The two a-links on the b-low and b-high sides require jumps A and C.
    The b-links require zero jump. If the largest absolute acceleration
    error is e, the sum of jump errors can have magnitude at most e times
    the sum of the four link lengths.
    """

    def sides(field, d):
        v = np.moveaxis(field, d, 0)
        return np.moveaxis(v[:-1], 0, d), np.moveaxis(v[1:], 0, d)

    low, high = sides(lengths[a], b)
    left, right = sides(lengths[b], a)
    active = (low > 0) & (high > 0) & (left > 0) & (right > 0)
    perimeter = low + high + left + right
    gap = np.abs(low - high)
    # A tolerance on dimensionless lengths excludes cancellation noise.
    defect = active & (gap > 1e-12 * perimeter)
    indices = np.flatnonzero(defect)
    row = dict(
        axis=AXES[a],
        transverse=AXES[b],
        loops=int(active.sum()),
        incompatible=len(indices),
        peak_bound=0.0,
        x="",
        y="",
        z="",
        low="",
        right="",
        high="",
        left="",
    )
    if len(indices):
        error = gap.flat[indices] / perimeter.flat[indices]
        k = np.argmax(error)
        i = np.unravel_index(indices[k], gap.shape)
        row.update(
            peak_bound=error[k],
            x=i[0],
            y=i[1],
            z=i[2],
            low=low[i],
            right=right[i],
            high=high[i],
            left=left[i],
        )
    return row


def measure(n, shift):
    wet = bracket(n, shift)
    if not math.isclose(wet.mean(), 1 - SOLID_M3, rel_tol=0.0, abs_tol=5e-13):
        raise ValueError("Incorrect displaced volume")
    reference = geometry(n, shift)
    lengths, moved = [], []
    for d in range(3):
        area = bracket(n, shift, d)
        length, volume = links(wet, area, d)
        # Check against analytic volume and open-area counts used in the
        # Rust pressure comparison. One whole end layer is prescribed.
        if (
            max(
                abs(volume / n**3 - reference[d][0]),
                abs(area.sum() / n**3 - reference[d][1]),
                abs(np.sum(length * area) / n**3 + 1 / n - (1 - SOLID_M3)),
            )
            > 5e-13
        ):
            raise ValueError(f"Unclosed bracket geometry {n} {shift} {d}")
        lengths.append(length)
        moved.append(volume / n**3)
    for a in range(3):
        for b in range(3):
            if a != b:
                yield dict(
                    n=n,
                    shift_cells=shift,
                    moved_m3=moved[a],
                    **circulation(lengths, a, b),
                )


def main():
    writer = None
    for n in DENSITIES:
        for shift in SHIFTS:
            for row in measure(n, shift):
                if writer is None:
                    writer = csv.DictWriter(sys.stdout, list(row), lineterminator="\n")
                    writer.writeheader()
                writer.writerow(row)


if __name__ == "__main__":
    main()
