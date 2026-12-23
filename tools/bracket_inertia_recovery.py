"""Admissible polynomial corrections on a fitted grid.

Use shifted Legendre modes P0=1, P1=2t-1, P2=6t²-6t+1 on 0 <= t <= 1.
Select a scalar along each trial direction by minimizing the squared
energy. The neighbor estimates affect tightness only. Shared traces are
essential to admissibility, including at partially surrounded edges.
"""

import math
from itertools import product

import numpy as np


def _ends(a, d):
    """Values below and above a shared coordinate, in XYZ order."""
    select = [slice(None)] * 3
    select[d] = slice(None, -1)
    lo = a[tuple(select)]
    select[d] = slice(1, None)
    return lo, a[tuple(select)]


def _linear_modes(a, skip=None):
    modes = {(0, 0, 0): a}
    for d in range(3):
        if d != skip:
            new = {}
            for indices, field in modes.items():
                lo, hi = _ends(field, d)
                new[indices] = (hi + lo) * 0.5
                new[indices[:d] + (1,) + indices[d + 1 :]] = (hi - lo) * 0.5
            modes = new
    return modes


def _average_secants(m, active, h):
    """Derivative of samples m along the first axis at active intervals."""
    ok = active[:-1] & active[1:]
    diff = np.where(ok, 2 * np.diff(m, axis=0) / (h[:-1] + h[1:]), 0.0)
    result = np.zeros_like(m)
    result[:-1] = diff
    result[1:] += diff
    result[1:-1] *= np.where(ok[:-1] & ok[1:], 0.5, 1.0)
    return result


def _edge_modes(values, fluid, widths, d):
    h = widths[d][:, None, None]
    slopes = np.diff(np.moveaxis(values, d, 0), axis=0) / h
    active = np.zeros(slopes.shape, dtype=bool)
    for y, z in product(range(2), repeat=2):
        active[:, y : y + active.shape[1] - 1, z : z + active.shape[2] - 1] |= (
            np.moveaxis(fluid, d, 0)
        )
    curvature = _average_secants(slopes, active, h)
    return np.moveaxis(h**2 * curvature / 12, 0, d)


def _potential_modes(values, fluid, widths):
    linear = _linear_modes(values)
    extra = {}
    for d in range(3):
        # Add an edge polynomial with zero endpoint values. Opposite
        # faces share the same edge coefficients even at a reentrant edge.
        edge = _edge_modes(values, fluid, widths, d)
        for i, coeff in _linear_modes(edge, skip=d).items():
            extra[i[:d] + (2,) + i[d + 1 :]] = coeff
            extra[i] = extra.get(i, 0.0) - coeff
    return linear, extra


def _inlet(modes, h):
    trace = sum(((-1) ** i) * c[0] for (i, j, k), c in modes.items() if j == k == 0)
    return float(np.sum(trace * h[1][0] * h[2][0]))


def _energy(a, b, h, volume):
    # P1' and P2' are orthogonal and have mean square 4 and 12.
    def term(i):
        weight = 0.0
        for d, n in enumerate(i):
            if n:
                transverse = math.prod(2 * m + 1 for j, m in enumerate(i) if j != d)
                weight = weight + (4 if n == 1 else 12) / (transverse * h[d] ** 2)
        return float(np.sum(weight * volume * a[i] * b[i]))

    return math.fsum(term(i) for i in sorted(a.keys() & b.keys()))


def _scale(cross, norm):
    # The cap also avoids amplifying roundoff for an affine field.
    scale = np.clip(cross / norm, -2.0, 2.0) if norm > 0 else 0.0
    return float(scale)


def recover_potential(edges, fluid, values, *, observe=None):
    if np.any(values[-1]):
        raise ValueError("Nonzero outlet trace")
    widths = tuple(np.diff(e) for e in edges)
    h = np.ix_(*widths)
    volume = h[0] * h[1] * h[2] * fluid
    base, extra = _potential_modes(values, fluid, widths)
    lo = 2 * _inlet(base, h) - _energy(base, base, h, volume) - edges[2][-1]
    cross = _inlet(extra, h) - _energy(base, extra, h, volume)
    norm = _energy(extra, extra, h, volume)
    scale = _scale(cross, norm)
    if observe is not None:
        observe(base, extra, scale)
    return dict(lower_m3=lo + scale * (2 * cross - scale * norm))


def _transverse_slopes(fluid, h, d, face):
    """Linear variations of the normal speed along each tangential axis."""
    active = np.zeros(face.shape, dtype=bool)
    lo, hi = _ends(active, d)
    hi |= fluid
    lo &= fluid
    # Only the outlet can change its normal trace on an exterior face.
    if d != 0:
        np.moveaxis(active, d, 0)[-1] = False
    for k in range(3):
        if k == d:
            continue
        slope = _average_secants(
            np.moveaxis(face, k, 0), np.moveaxis(active, k, 0), np.moveaxis(h[k], k, 0)
        )
        yield k, np.moveaxis(slope, 0, k) * (0.5 * h[k])


def _flux_modes(widths, fluid, faces):
    """Yield face means, tangential coefficients and cell bubble coefficients."""
    h = np.ix_(*widths)
    normal, slopes = [], {}
    bubble = [np.zeros(fluid.shape) for _ in range(3)]
    for d, integrated in enumerate(faces):
        area = math.prod(h[k] for k in range(3) if k != d)
        v = integrated / area
        normal.append(v)
        for k, s in _transverse_slopes(fluid, h, d, v):
            slopes[d, k] = s
            # s varies linearly in d. Its divergence multiplies P1(k).
            # Subtract the antiderivative in k, zero at both k faces.
            bubble[k] -= np.diff(s, axis=d) * (h[k] / (6 * h[d]))
    return normal, slopes, bubble


def recover_flux(edges, fluid, faces, *, observe=None):
    widths = tuple(np.diff(e) for e in edges)
    h = np.ix_(*widths)
    volume = h[0] * h[1] * h[2] * fluid
    normal, slopes, bubble = _flux_modes(widths, fluid, faces)
    base, cross, norm = 0.0, 0.0, 0.0
    for d in range(3):
        lo, hi = _ends(normal[d], d)
        base += np.sum(volume * (lo**2 + lo * hi + hi**2)) / 3
        # P2-1 has mean -1 and mean square 6/5.
        cross += np.sum(volume * bubble[d] * (lo + hi)) / 2
        norm += np.sum(volume * bubble[d] ** 2) * 1.2
    for (d, _), s in slopes.items():
        lo, hi = _ends(s, d)
        norm += np.sum(volume * (lo**2 + lo * hi + hi**2)) / 9
    scale = _scale(cross, norm)
    if observe is not None:
        observe(normal, slopes, bubble, scale)
    return dict(
        upper_m3=float(base - edges[2][-1] - scale * (2 * cross - scale * norm))
    )
