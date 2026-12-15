"""Local pressure diagnostics at the two Y extrema of a 45° periodic prism.

Use one window of prism_field.load(), the corresponding run and its checked
prism_pressure._read() arrays. The fitted pressure at a buried cell centre
uses the closest wall value. All loads have a one metre span.
"""

import math

import numpy as np

import prism_flux
import prism_pressure


_RADIUS = math.sqrt(2) / 8
_CLASSES = ("clear", "single", "adjacent", "mixed")


def _connections(n, center, data):
    """Interior open faces, each with both cell indices and nearest tip distance."""
    for axis, key in enumerate(("ax", "ay")):
        normal, start, left, right, wet = prism_flux._segments(
            "diamond", n, center, axis
        )
        prism_pressure._close(wet, data[key], "diamond aperture")
        if np.any((wet == 0) != (data[key] == 0)):
            raise ValueError("Inconsistent open face mask")
        high = np.nonzero((normal > 0) & (data[key] > 0))
        low = (high[0] - axis, high[1] - (1 - axis))
        if np.any((data["wet"][low] <= 0) | (data["wet"][high] <= 0)):
            raise ValueError("Disconnected open face")
        # A face straddling a tip can have two disjoint wet segments.
        distances = []
        for length, mid in ((left, left / 2), (1 - right, (1 + right) / 2)):
            a, b = normal[high] / n, (start[high] + mid[high]) / n
            x, y = (a, b) if axis == 0 else (b, a)
            d = np.hypot(x - center, abs(y - 0.5) - _RADIUS)
            distances.append(np.where(length[high] > 0, d, np.inf))
        yield low, high, np.minimum(*distances)


def _classes(patches, data, connections):
    """Rank cells by wall orientation and immediate changes across open faces."""
    n = data["wet"].shape[0]
    if not np.array_equal(patches[:, :2], np.floor(n * patches[:, 2:4])):
        raise ValueError("Mismatched patch cell")
    i, j = patches[:, :2].T.astype(int)
    sx, sy = patches[:, 4:6].T
    bits = np.zeros_like(data["wet"], dtype=int)
    # One bit per quadrant. Two set bits mean that a tip lies in this cell.
    np.bitwise_or.at(bits, (j, i), 1 << (2 * (sx > 0) + (sy > 0)))
    adjacent = np.zeros_like(bits, dtype=bool)
    for low, high, _ in connections:
        a, b = bits[low], bits[high]
        kink = (a != 0) & (b != 0) & (a != b)
        adjacent[low] |= kink
        adjacent[high] |= kink
    mixed = (bits & (bits - 1)) != 0
    return np.select([mixed, adjacent, bits != 0], [3, 2, 1], default=0)


def _groups(region, mask, classes, include_clear=False):
    yield region, mask
    for k, label in enumerate(_CLASSES):
        if k or include_clear:
            yield region + "_" + label, mask & (classes == k)


def _integrate(field, center, sx, sy, lo, hi):
    # Q1 restricted to the fitted wall (t=1) is linear between X knots.
    # Integrate -p n_x ds = -sign(sx) p dx on each clipped fragment.
    ids, points, weights = [], [], []
    for k in np.flatnonzero(hi > lo):
        knots = field.x[(lo[k] < field.x) & (field.x < hi[k])]
        cuts = np.r_[lo[k], knots, hi[k]]
        dx = np.diff(cuts)
        ids.extend([k] * len(dx))
        points.append(cuts[:-1] + dx / 2)
        weights.append(-np.sign(sx[k]) * dx)
    x = np.concatenate(points)
    y = 0.5 + np.sign(sy[ids]) * (_RADIUS - abs(x - center))
    loads = np.concatenate(weights) * field.sample(x, y)
    return np.bincount(ids, weights=loads, minlength=len(sx))


def _loads(field, center, radii, patches, fitted, classes):
    i, j = patches[:, :2].T.astype(int)
    x, y, sx, sy = patches[:, 2:6].T
    width = abs(sy)
    prism_pressure._close(abs(sx), width, "diamond patch slope")
    prism_pressure._close(abs(x - center) + abs(y - 0.5), _RADIUS, "diamond wall")
    if np.any((sx * (x - center) <= 0) | (sy * (y - 0.5) <= 0)):
        raise ValueError("Invalid diamond patch orientation")
    result = {}
    for region, radius in radii.items():
        span = radius / math.sqrt(2)
        lo = np.maximum(x - width / 2, center - span)
        hi = np.minimum(x + width / 2, center + span)
        direct = _integrate(field, center, sx, sy, lo, hi)
        fraction = np.maximum(hi - lo, 0) / width
        area = fraction * np.hypot(sx, sy)
        prism_pressure._close(area.sum(), 4 * min(radius, 0.25), "diamond wall area")
        for key, mask in _groups(region, fraction > 0, classes[j, i]):
            s, f = (float(fraction[mask] @ p[mask, 8]) for p in (patches, fitted))
            d = float(direct[mask].sum())
            result[key] = dict(
                patches=int(mask.sum()),
                area_m2=float(area[mask].sum()),
                solver_n=s,
                fitted_n=f,
                direct_n=d,
                field_error_n=s - f,
                sampling_error_n=f - d,
                error_n=s - d,
            )
    prism_pressure._close(
        result["all"]["direct_n"], field.pressure_n, "fitted pressure"
    )
    prism_pressure._close(
        result["fixed"]["direct_n"], sum(field.bands_n[3:5]), "outer bands"
    )
    return result


def _gradient_metrics(error, ref, mask):
    count = int(mask.sum())
    return dict(
        faces=count,
        rms_pa_m=float(np.linalg.norm(error[mask]) / math.sqrt(max(1, count))),
        ref_rms_pa_m=float(np.linalg.norm(ref[mask]) / math.sqrt(max(1, count))),
        peak_pa_m=float(np.max(abs(error[mask]), initial=0.0)),
    )


def _gradients(n, radii, actual, sampled, inside, classes, connections):
    parts = []
    for low, high, distance in connections:
        parts.append(
            (
                distance,
                np.maximum(classes[low], classes[high]),
                ~(inside[low] | inside[high]),
                n * (actual[high] - actual[low]),
                n * (sampled[high] - sampled[low]),
            )
        )
    dist, rank, outside, solver, ref = map(np.concatenate, zip(*parts, strict=True))
    result = {}
    error = solver - ref
    for region, radius in radii.items():
        for key, mask in _groups(region, dist <= radius, rank, include_clear=True):
            values = _gradient_metrics(error, ref, mask)
            exterior = _gradient_metrics(error, ref, mask & outside)
            values.update({"exterior_" + k: v for k, v in exterior.items()})
            result[key] = values
    return result


def compare(driver, run, field, data, *, patches=None):
    """Report signed X loads in N and face-normal gradient errors in Pa/m.

    'all' covers the full prism wall or all interior open faces. 'fixed'
    and 'two' select 1/16 m and two voxel widths from each Y tip.
    Wall loads use exact arclength clipping, prorating the solver's uniform
    load over each patch. The same linear reconstruction is applied to
    fitted cell samples. 'direct_n' integrates the fitted wall trace.
    The field error is solver minus fitted, the sampling error is fitted
    minus direct. Their sum is the signed solver bias.

    Gradients are Cartesian differences of the two fields on the same open
    faces, counted once without area weighting. Select by Euclidean distance
    to either wet segment midpoint. Exterior statistics omit faces touching
    a buried centre. Empty groups have zero count and zero metrics.

    The higher ranked incident cell determines the face group. Mixed cells
    carry multiple wall orientations. Adjacent cells have one orientation
    and an open face to a different orientation. Single cells have only one
    orientation with no such neighbour. Clear cells have no wall.
    """
    n = run["n"]
    if run["shape"] != "diamond" or field.case.shape != "diamond":
        raise ValueError("Expected a 45 degree diamond prism")
    shift = run["shift_x_cells"] / n
    if abs(field.case.shift_m - shift) > 1e-13 or field.case.steps % run["steps"]:
        raise ValueError("Mismatched fitted case or clock")
    center = 0.75 + shift
    radii = dict(all=np.inf, fixed=1 / 16, two=2 / n)
    x, y = (data["i"] + 0.5) / n, (data["j"] + 0.5) / n
    actual = data[field.window + "_pa"]
    sampled = field.sample(x, y)
    if patches is None:
        patches = prism_pressure._probe(driver, run, actual)
    fitted = prism_pressure._probe(driver, run, sampled)
    if not np.array_equal(patches[:, :7], fitted[:, :7]):
        raise ValueError("Pressure-dependent patch geometry")
    connections = list(_connections(n, center, data))
    classes = _classes(patches, data, connections)
    return dict(
        loads=_loads(field, center, radii, patches, fitted, classes),
        gradients=_gradients(
            n, radii, actual, sampled, field.inside(x, y), classes, connections
        ),
    )
