"""Compare aperture-mean velocities for the periodic prism over one window.

Probe the normal velocity on each low X or low Y face. Count each face once,
including when a prism tip leaves two separate wet segments. Fluxes refer to
the whole metre of span. Summing absolute flux errors over interior grid faces
measures local disagreement. It cannot establish global mass closure.
"""

import math

import numpy as np


_R = math.sqrt(2) / 8
_ROUND = 4096 * np.finfo(float).eps
_POINTS, _WEIGHTS = np.polynomial.legendre.leggauss(8)


def _segments(shape, n, center, axis):
    """Clip a line of fixed normal coordinate in units of voxel widths."""
    j, i = np.indices((n, 2 * n))
    normal, start = (i, j) if axis == 0 else (j, i)
    c, mid = (center, 0.5) if axis == 0 else (0.5, center)
    distance = abs(normal - n * c)
    if shape == "diamond":
        reach = np.maximum(0.0, n * _R - distance)
    else:
        # Faces coincident with a square side are blocked too.
        reach = np.where(distance <= n / 8 + _ROUND, n / 8, 0.0)
    offset = n * mid - start
    left = np.where(reach > 0, np.clip(offset - reach, 0.0, 1.0), 1.0)
    right = np.where(reach > 0, np.clip(offset + reach, 0.0, 1.0), 1.0)
    wet = left + (1.0 - right)
    # Match the solver's endpoint roundoff rule. Never divide a short
    # surviving segment by a padded aperture.
    wet = np.where(wet <= _ROUND, 0.0, np.where(wet >= 1 - _ROUND, 1.0, wet))
    return normal, start, left, right, wet


def _distances(shape, n, center, axis, normal, tangent):
    """Distances to the surface and nearest vertex in voxel widths."""
    x, y = (normal, tangent) if axis == 0 else (tangent, normal)
    dx, dy = x - n * center, y - n / 2
    if shape == "diamond":
        dx, dy = (dx - dy) / math.sqrt(2), (dx + dy) / math.sqrt(2)
    a, b = abs(dx) - n / 8, abs(dy) - n / 8
    return np.hypot(np.maximum(a, 0), np.maximum(b, 0)), np.hypot(a, b)


def _knots(shape, center, field, axis, fixed):
    """Intersections with fitted element edges along a Cartesian line."""
    if axis == 0:
        y = field.t
        if shape == "diamond":
            y = y * (0.5 - max(0.0, _R - abs(fixed - center)))
        return np.r_[y, 1 - y]
    if shape == "square":
        return field.x
    # Solve y = t h(x) on each sloping part of the mapped strip.
    d = _R - 0.5 + min(fixed, 1 - fixed) / field.t[1:]
    d = d[(d > 0) & (d < _R)]
    return np.r_[field.x, center - d, center + d]


def _sample(shape, n, center, field, axis, normal, start, left, right, wet):
    # Partition each segment at every element edge. Eight-point quadrature
    # integrates Q2 traces exactly except for the rational horizontal traces
    # in sloping elements. Accumulate both wet segments into one face mean.
    ids, points, weights = [], [], []
    for k, fixed in enumerate(normal / n):
        knots = _knots(shape, center, field, axis, fixed) * n - start[k]
        for lo, hi in ((0.0, left[k]), (right[k], 1.0)):
            if hi <= lo:
                continue
            cuts = np.unique(np.r_[lo, knots[(lo < knots) & (knots < hi)], hi])
            half = np.diff(cuts)[:, None] / 2
            tangent = cuts[:-1, None] + half * (1 + _POINTS)
            points.append((start[k] + tangent).ravel() / n)
            weights.append((half * _WEIGHTS).ravel() / wet[k])
            ids.extend([k] * tangent.size)
    fixed, tangent = normal[ids] / n, np.concatenate(points)
    x, y = (fixed, tangent) if axis == 0 else (tangent, fixed)
    velocity = field.velocity(x, y)[axis]
    mean = np.bincount(ids, weights=np.concatenate(weights) * velocity)
    if not np.isfinite(mean).all():
        raise ValueError("Nonfinite fitted face velocity")
    return mean


def _faces(shape, n, center, field, axis, speed, aperture):
    normal, start, left, right, wet = _segments(shape, n, center, axis)
    defect = abs(wet - aperture).max()
    if defect > 1e-11 or np.any((wet == 0) != (aperture == 0)):
        raise ValueError("Apertures disagree with the prescribed prism")

    # Test both wet midpoints, since their centroid could be inside a tip.
    distances = []
    for length, mid in ((left, left / 2), (1 - right, (1 + right) / 2)):
        d = _distances(shape, n, center, axis, normal, start + mid)
        distances.append(np.where(length > 0, d, np.inf))
    surface, vertex = np.minimum(*distances)
    near = (wet > 0) & (surface <= 2 + _ROUND)
    ref = _sample(
        shape,
        n,
        center,
        field,
        axis,
        normal[near],
        start[near],
        left[near],
        right[near],
        wet[near],
    )
    return float(defect), (wet[near], vertex[near] <= 2 + _ROUND, speed[near], ref)


def _metrics(mask, area, measured, ref):
    error = measured[mask] - ref[mask]
    flux = area[mask] * error
    count = error.size
    scale = math.sqrt(max(1, count))
    rms = float(np.linalg.norm(error)) / scale
    target = float(np.linalg.norm(ref[mask])) / scale
    return dict(
        count=count,
        area_m2=float(area[mask].sum()),
        rms_m_s=rms,
        ref_rms_m_s=target,
        pct=100 * rms / target if target else 0.0,
        flux_rms_m3_s=float(np.linalg.norm(flux)) / scale,
        flux_abs_m3_s=float(abs(flux).sum()),
        peak_m_s=float(abs(error).max(initial=0)),
    )


def compare(shape, n, shift_m, field, u, v, ax, ay):
    """Compare mean velocities and open fractions on (n, 2*n) arrays.

    The fitted field supplies x and t element edges and the velocity
    sampler. Near and corner use a two-cell Euclidean radius from the wall or
    nearest vertex to either wet segment midpoint. Small means at most
    one quarter open. RMS gives each face equal weight. Percentage uses
    the same group's reference RMS. Empty groups have count zero and
    zero placeholders. Treat pct as undefined when ref_rms_m_s is zero.
    """
    if (
        shape not in ("diamond", "square")
        or type(n) is not int
        or n not in range(8, 129, 8)
    ):
        raise ValueError("Invalid prism or grid")
    center = 0.75 + shift_m
    margin = (0.125 if shape == "square" else _R) + 2 / n
    if not margin <= center <= 2 - margin:
        raise ValueError("Invalid prism placement")
    case = getattr(field, "case", None)
    if case is not None and (
        case.shape != shape or abs(case.shift_m - shift_m) > 1e-13
    ):
        raise ValueError("Mismatched fitted prism")
    pairs = []
    for axis, (speed, fraction) in enumerate(((u, ax), (v, ay))):
        speed, fraction = np.asarray(speed, float), np.asarray(fraction, float)
        for a in (speed, fraction):
            if a.shape != (n, 2 * n) or not np.isfinite(a).all():
                raise ValueError("Invalid velocity or aperture array")
        if fraction.min() < 0 or fraction.max() > 1:
            raise ValueError("Invalid face fraction")
        pairs.append(_faces(shape, n, center, field, axis, speed, fraction))
    (dx, x), (dy, y) = pairs
    wet, corner, measured, ref = (np.r_[a, b] for a, b in zip(x, y, strict=True))
    partial = wet < 1
    cross = np.arange(len(wet)) >= len(x[0])
    groups = dict(
        near=wet > 0,
        full=~partial,
        partial=partial,
        small=wet <= 0.25 + _ROUND,
        corner=corner,
        side=~corner,
        x_near=~cross,
        y_near=cross,
        y_corner=cross & corner,
        y_side=cross & ~corner,
        x_partial=~cross & partial,
        y_partial=cross & partial,
    )
    result = dict(
        max_fraction_error=max(dx, dy),
        min_partial=float(wet[partial].min()) if partial.any() else 0.0,
    )
    for group, mask in groups.items():
        for name, value in _metrics(mask, wet / n, measured, ref).items():
            if not math.isfinite(value):
                raise ValueError("Nonfinite velocity or flux comparison")
            result[f"{group}_{name}"] = value
    return result
