"""Local errors in normal velocity and volume rate around prism corners.

Use the first-layer patch geometry from voxel_cut_prism --pressure. The
oriented area vectors there already include the full metre of periodic span.
"""

import math

import numpy as np

import prism_flux as flux


def _cells(shape, n, ax, ay, patches):
    """Encode the set of outward normals in each wet cell as a bit mask."""
    p = np.asarray(patches, float)
    if p.ndim != 2 or p.shape[1] != 19 or not np.isfinite(p).all():
        raise ValueError("Expected the pressure probe's finite 19-column patch table")
    if (p[:, :2] < 0).any() or (p[:, :2] >= [2 * n, n]).any():
        raise ValueError("Wall cell outside the grid")
    i, j = p[:, :2].astype(int).T
    offset = p[:, 2:4] * n - p[:, :2]
    if (p[:, :2] % 1 != 0).any() or np.any(abs(offset - 0.5) > 0.5 + flux._ROUND):
        raise ValueError("Patch centroid outside its wall cell")
    sx, sy = p[:, 4:6].T * n
    size = np.hypot(sx, sy)
    if np.any(size <= 0) or not math.isclose(size.sum(), n, rel_tol=1e-11):
        raise ValueError("Incorrect wall area")
    if shape == "diamond":
        valid = abs(abs(sx) - abs(sy)) <= flux._ROUND
    else:
        valid = (sx == 0) | (sy == 0)
    if not valid.all():
        raise ValueError("Incorrect wall orientation")
    # Surface closure in each cell fixes the signs and checks that the
    # supplied patches belong to this placement and density.
    for axis, (s, a) in enumerate(((sx, ax), (sy, ay))):
        wall = np.zeros_like(a)
        np.add.at(wall, (j, i), s)
        if not np.allclose(
            wall, np.diff(a, axis=1 - axis, append=1), atol=1e-11, rtol=0
        ):
            raise ValueError("Patch normals disagree with face apertures")
    code = (4 + 3 * np.sign(sx) + np.sign(sy)).astype(int)
    directions = np.zeros_like(ax, dtype=int)
    np.bitwise_or.at(directions, (j, i), 1 << code)
    # A triangular wet section has one plane and two perpendicular open
    # legs. Its large neighbour along the same side has four open faces.
    x = (ax > 0).astype(int)
    y = (ay > 0).astype(int)
    nx = x + np.pad(x[:, 1:], ((0, 0), (0, 1)), constant_values=1)
    ny = y + np.pad(y[1:], ((0, 1), (0, 0)), constant_values=1)
    triangle = (shape == "diamond") & (nx == 1) & (ny == 1)
    large = (nx == 2) & (ny == 2)
    return directions, triangle, large


def _topology(cells, i, j, axis, partial):
    """Identify the two cells on either side of each low X or Y face."""
    high = j, i
    # On a duct opening the incident interior cell is uncut.
    low = np.maximum(0, j - axis), np.maximum(0, i - (1 - axis))
    normals, triangle, large = cells
    a, b = normals[low], normals[high]
    multi = ((a & (a - 1)) != 0) | ((b & (b - 1)) != 0)
    turn = partial & ~multi & (a != 0) & (b != 0) & (a != b)
    pair = (triangle[low] & large[high]) | (triangle[high] & large[low])
    slope = partial & ~multi & (a == b) & (a != 0) & pair
    return dict(
        multi_all=multi,
        multi=partial & multi,
        turn=turn,
        triangle=slope,
        other=partial & ~(multi | turn | slope),
    )


def _groups(shape, n, center, axis, segments):
    normal, start, left, right, wet = segments
    distances = []
    for length, mid in ((left, left / 2), (1 - right, (1 + right) / 2)):
        tangent = start + mid
        wall, vertex = flux._distances(shape, n, center, axis, normal, tangent)
        if shape == "diamond":
            x, y = (normal, tangent) if axis == 0 else (tangent, normal)
            vertex = np.hypot(x - n * center, abs(y - n / 2) - n * flux._R)
        distances.append(np.where(length > 0, (wall, vertex), np.inf))
    wall, vertex = np.minimum(*distances)
    near = (wet > 0) & (wall <= 2 + flux._ROUND)
    outer2 = (wet > 0) & (vertex <= 2 + flux._ROUND)
    outer16 = (wet > 0) & (vertex <= n / 16 + flux._ROUND)
    selected = near | outer16
    return selected, near[selected], outer2[selected], outer16[selected]


def _peak(mask, measured, reference, wet, i, j, x, y):
    if not mask.any():
        return dict(
            i=-1,
            j=-1,
            x_m=0.0,
            y_m=0.0,
            fraction=0.0,
            measured_m_s=0.0,
            reference_m_s=0.0,
        )
    k = np.argmax(np.where(mask, abs(measured - reference), -1.0))
    return dict(
        i=int(i[k]),
        j=int(j[k]),
        x_m=float(x[k]),
        y_m=float(y[k]),
        fraction=float(wet[k]),
        measured_m_s=float(measured[k]),
        reference_m_s=float(reference[k]),
    )


def compare(shape, n, shift_m, field, u, v, ax, ay, patches):
    """Return X and Y face errors for each spatial and topological group.

    outer2 and outer16 are disks of radii 2/n and 1/16 m about the top
    and bottom diamond tips (all four vertices on the aligned control).
    rest2 and rest16 exclude those disks from the 2/n wall strip. Test
    membership at each wet segment midpoint. The partial faces partition
    into multi (either cell with multiple wall directions), turn (two
    different single planes), triangle (a wet triangle and four-open-face
    neighbour on one plane) and other. multi_all includes full faces too.

    For a peak absolute speed error, i,j identify the low face and x_m,y_m
    its wet centroid. Both speeds have their original Cartesian signs.
    An empty group has count zero and indices -1. Flux sums count each
    sampled face once and depend on how many faces lie inside a disk.
    """
    if (
        shape not in ("diamond", "square")
        or type(n) is not int
        or n not in range(8, 129, 8)
    ):
        raise ValueError("Invalid prism or grid")
    center = 0.75 + shift_m
    margin = (0.125 if shape == "square" else flux._R) + 2 / n
    if not margin <= center <= 2 - margin:
        raise ValueError("Invalid prism placement")
    case = getattr(field, "case", None)
    if case is not None and (
        case.shape != shape or abs(case.shift_m - shift_m) > 1e-13
    ):
        raise ValueError("Mismatched fitted prism")
    u, v, ax, ay = (np.asarray(a, float) for a in (u, v, ax, ay))
    if any(a.shape != (n, 2 * n) or not np.isfinite(a).all() for a in (u, v, ax, ay)):
        raise ValueError("Invalid velocity or aperture array")
    cells = _cells(shape, n, ax, ay, patches)
    result = {}
    for axis, (label, speed, aperture) in enumerate((("x", u, ax), ("y", v, ay))):
        segments = flux._segments(shape, n, center, axis)
        a = segments[-1]
        if (
            aperture.min() < 0
            or aperture.max() > 1
            or np.any((a == 0) != (aperture == 0))
            or abs(a - aperture).max() > 1e-11
        ):
            raise ValueError("Mismatched aperture")
        keep, near, outer2, outer16 = _groups(shape, n, center, axis, segments)
        j, i = np.where(keep)
        normal, start, left, right, wet = (z[keep] for z in segments)
        ref = flux._sample(
            shape, n, center, field, axis, normal, start, left, right, wet
        )
        measured = speed[keep]
        tangent = (start + (left**2 + (1 - right) * (1 + right)) / (2 * wet)) / n
        x, y = (normal / n, tangent) if axis == 0 else (tangent, normal / n)
        partial = wet < 1
        groups = dict(
            near=near,
            partial=partial,
            outer2=outer2,
            outer16=outer16,
            rest2=near & ~outer2,
            rest16=near & ~outer16,
            outer16_near=outer16 & near,
            outer2_partial=outer2 & partial,
            outer16_partial=outer16 & partial,
            **_topology(cells, i, j, axis, partial),
        )
        for name, mask in groups.items():
            row = flux._metrics(mask, wet / n, measured, ref)
            row.update(_peak(mask, measured, ref, wet, i, j, x, y))
            row["flux_at_peak_m3_s"] = (
                (row["measured_m_s"] - row["reference_m_s"]) * row["fraction"] / n
            )
            if not all(map(math.isfinite, row.values())):
                raise ValueError("Nonfinite face comparison")
            result[f"{label}_{name}"] = row
    return result
