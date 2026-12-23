"""Surface area fractions around the edges of the stationary example bracket.

Group all triangular fragments with the same face label and X-fast cell ID.
Applying the fractions to the group's load or power assumes a uniform density
over its clipped face. The bands have a fixed physical width in metres.
"""

import math
from operator import index

from bracket_patches import DEPTH, FACES, FULL, INNER, SHORT


REGIONS = ("interior", "convex_edge", "reentrant_edge", "convex_vertex")
_BY_NAME = {
    name: (axis, sign, plane, rectangles)
    for (axis, sign, plane), (name, rectangles) in FACES.items()
}


def _clipped(n, cell, name):
    try:
        n, cell = index(n), index(cell)
    except TypeError:
        raise ValueError("Expected integer grid size and cell ID") from None
    if not 8 <= n <= 256 or not 0 <= cell < n**3:
        raise ValueError("Invalid bracket grid size or cell ID")
    if not isinstance(name, str) or name not in _BY_NAME:
        raise ValueError("Unknown bracket face")

    axis, sign, plane, rectangles = _BY_NAME[name]
    bounds = [(i / n, (i + 1) / n) for i in (cell % n, cell // n % n, cell // n**2)]
    lo, hi = bounds.pop(axis)
    # On a grid plane only the exterior cell owns the wall.
    if not (lo <= plane < hi if sign > 0 else lo < plane <= hi):
        raise ValueError("Cell is on the wrong side of the bracket plane")
    (u0, u1), (v0, v1) = bounds
    pieces = []
    for (a, b), (c, d) in rectangles:
        left, right = max(u0, a), min(u1, b)
        bottom, top = max(v0, c), min(v1, d)
        if left < right and bottom < top:
            pieces.append((left, right, bottom, top))
    if not pieces:
        raise ValueError("Cell misses the bracket face")
    return axis, plane, pieces


def area(n, cell, name):
    """Area in square metres of the entire named face within the cell."""
    _, _, pieces = _clipped(n, cell, name)
    return math.fsum((b - a) * (d - c) for a, b, c, d in pieces)


def _split(lo, hi, axis, w):
    # The notch changes the cross section at INNER[0]. The other cuts are
    # exactly where the distance to an incident plane crosses the band width.
    corner = INNER[0]
    cuts = (
        (DEPTH[0] + w, DEPTH[1] - w)
        if axis == 2
        else (FULL[0] + w, corner - w, corner, corner + w, FULL[1] - w)
    )
    start = lo
    for end in cuts:
        if start < end < hi:
            yield (start + end) / 2, end - start
            start = end
    yield (start + hi) / 2, hi - start


def _region(x, y, z, w):
    # The reentrant line includes its endpoints. On each cap its L-infinity
    # neighbourhood covers three quadrants of the square about the notch.
    corner = INNER[0]
    if max(abs(x - corner), abs(y - corner)) < w:
        return "reentrant_edge"

    # Count the physical wall directions within the band. The internal
    # rectangle seam across each cap has no effect on this test.
    x_max = corner if y > corner else FULL[1]
    y_max = corner if x > corner else FULL[1]
    near_x = min(x - FULL[0], x_max - x) < w
    near_y = min(y - FULL[0], y_max - y) < w
    near_z = min(z - DEPTH[0], DEPTH[1] - z) < w
    return {1: "interior", 2: "convex_edge", 3: "convex_vertex"}[
        near_x + near_y + near_z
    ]


def fractions(n, cell, name, width=1 / 32):
    """Fractions by region for one face and cell, with L-infinity bands.

    Width must resolve at the bracket coordinates and be at most half the
    shortest side so bands around distinct parallel edges do not overlap.
    """
    if (
        not isinstance(width, (int, float))
        or not math.ulp(FULL[1]) <= width <= (SHORT[1] - SHORT[0]) / 2
    ):
        raise ValueError("Invalid bracket edge band width")
    # Keep the direction count in Python integer arithmetic even for a
    # floating scalar whose comparison returns a library Boolean.
    width = float(width)
    axis, plane, pieces = _clipped(n, cell, name)
    u, v = (i for i in range(3) if i != axis)
    areas = dict.fromkeys(REGIONS, 0.0)
    for a, b, c, d in pieces:
        for s, du in _split(a, b, u, width):
            for t, dv in _split(c, d, v, width):
                # Each tile is entirely in one region after the cuts.
                point = [s, t]
                point.insert(axis, plane)
                areas[_region(*point, width)] += du * dv
    total = math.fsum(areas.values())
    return {key: value / total for key, value in areas.items()}
