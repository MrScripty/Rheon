"""Evaluate prism viscous stencils on window-mean transverse velocities.

The inputs are endpoint averages from --fields and fitted aperture means.
Forces are proxies for the instantaneous stencil on those means. The
quadratic forms give power on mean velocities, not mean dissipation.
Neither reconstruction uses the solver's pre-viscosity stage.
"""

import math

import numpy as np

import prism_corner_flux as corner
import prism_flux as flux


_MU = 0.01  # Pa s, shared by the two laminar prism calculations.


def _geometry(shape, n, center, ax, ay, wet, patches):
    """Validate the panel and opening data independently of the saved masses."""
    directions, triangle, large = corner._cells(shape, n, ax, ay, patches)
    i, j = patches[:, :2].astype(int).T
    pieces = []
    for axis, aperture in enumerate((ax, ay)):
        segments = flux._segments(shape, n, center, axis)
        clipped = segments[-1]
        if np.any((clipped == 0) != (aperture == 0)) or not np.allclose(
            clipped, aperture, atol=1e-11, rtol=0
        ):
            raise ValueError("Invalid prism aperture")
        # Integrate div((x - xc) e_x) over the wet part and repeat along Y.
        # Exterior faces have unit fraction and wall normals point into fluid.
        high = np.roll(aperture, -1, axis=1 - axis)
        if axis:
            high[-1, :] = 1
        else:
            high[:, -1] = 1
        volume = 0.5 * (aperture + high)
        offset = n * patches[:, 2 + axis] - patches[:, axis] - 0.5
        np.add.at(volume, (j, i), -offset * n * patches[:, 4 + axis])
        if not np.allclose(volume, wet, atol=1e-11, rtol=0):
            raise ValueError("Invalid wet cell volume")
        pieces.append(segments)
    bits = directions[j, i]
    single = (bits & (bits - 1)) == 0
    return pieces, single & triangle[j, i], single & large[j, i]


def _legs(n, p, wet, ax, ay, triangle, large):
    """A wet triangle uses its outward legs. A dry triangle uses the reverse."""
    i, j = p[:, :2].astype(int).T
    s = p[:, 4:6] * n  # oriented area / full Cartesian face area
    x, y = np.sign(s).astype(int).T
    volume = wet[j, i]
    half_product = abs(s[:, 0] * s[:, 1]) / 2
    triangle = triangle & (volume > 0) & (abs(volume - half_product) <= 1e-9 * volume)
    large = (
        large & (volume > 0.5) & np.isclose(1 - volume, half_product, rtol=1e-9, atol=0)
    )
    large &= (wet[j, i - x] > 0.5) | (wet[j - y, i] > 0.5)
    indices = []
    distances = []
    area = np.hypot(*p[:, 4:6].T)
    for axis, a in enumerate((ax, ay)):
        pos = s[:, axis] > 0
        front = j + axis * pos, i + (1 - axis) * pos
        back = j + axis * ~pos, i + (1 - axis) * ~pos
        triangle &= (a[back] == 0) & np.isclose(
            a[front], abs(s[:, axis]), rtol=1e-10, atol=0
        )
        large &= (a[back] > 0) & (a[back] < 1)
        large &= np.isclose(a[front], 1, atol=1e-10, rtol=0) & np.isclose(
            1 - a[back], abs(s[:, axis]), rtol=1e-10, atol=0
        )
        distances.append(0.5 * abs(p[:, 5 - axis] / area) * a[back] / n)
        indices.append((front, back))
    # On the diamond a leg's first normal moment per unit area is its
    # length divided by 2 sqrt(2). The two partial legs must agree.
    mean = 0.5 * (distances[0] + distances[1])
    large &= (mean > 0) & (abs(distances[0] - distances[1]) <= 1e-9 * mean)
    use = triangle | large
    faces = [
        tuple(np.where(triangle, f, b)[use] for f, b in zip(front, back, strict=True))
        for front, back in indices
    ]
    distance = np.where(triangle, volume / (n * n * area), mean)
    return use, triangle[use], area[use], distance[use], faces


def _forces(p, wet, triangle, area, distance, u, v):
    # In a triangular section exactly one end of each transverse row is
    # fixed. Its velocity is zero, so the reaction on the solid is +k u
    # for either orientation. Both ends are free in the larger cells.
    # Units use one metre of span and h_x = h_y = 1/n.
    i, j = p[:, :2].astype(int).T
    bulk = 2 * _MU * wet[j, i] * triangle
    tx, ty = -p[:, 5] / area, p[:, 4] / area
    k = _MU * area / distance
    speed = tx * u + ty * v
    return dict(
        normal_x_n=bulk * u,
        normal_y_n=bulk * v,
        normal_proxy_w=bulk * (u * u + v * v),
        shear_x_n=k * speed * tx,
        shear_y_n=k * speed * ty,
        shear_proxy_w=k * speed**2,
    )


def compare(shape, n, shift_m, field, u, v, ax, ay, patches, wet):
    """Evaluate the wet-triangle and larger tip-cell stencils independently.

    Same inputs as prism_corner_flux.compare plus the wet cell fractions.
    The square control has no eligible patches. Each force points to the
    solid. The normal term covers only the constrained bulk rows of the
    eligible cells. The shear term evaluates the trial wall rule irrespective
    of which solver produced the fields. ref_ keys use the same discrete
    operators on fitted aperture velocities. Powers use the window mean
    velocities, not instantaneous stage data or averaged powers.

    Prorate each row by its patch overlap with disks about the outer Y
    tips of radius 2/n or 1/16 m. A split patch counts in both regions.
    """
    if (
        shape not in ("diamond", "square")
        or type(n) is not int
        or n not in range(8, 129, 8)
    ):
        raise ValueError("Invalid prism or grid")
    center = 0.75 + shift_m
    margin = (flux._R if shape == "diamond" else 0.125) + 2 / n
    if not margin <= center <= 2 - margin:
        raise ValueError("Invalid prism placement")
    case = getattr(field, "case", None)
    if case is not None and (
        case.shape != shape or abs(case.shift_m - shift_m) > 1e-13
    ):
        raise ValueError("Mismatched fitted prism")
    u, v, ax, ay, wet = (np.asarray(a, float) for a in (u, v, ax, ay, wet))
    if any(
        a.shape != (n, 2 * n) or not np.isfinite(a).all() for a in (u, v, ax, ay, wet)
    ):
        raise ValueError("Invalid face or cell arrays")
    if any(a.min() < 0 or a.max() > 1 for a in (ax, ay, wet)):
        raise ValueError("Invalid fraction")
    p = np.asarray(patches, float)
    pieces, triangle, large = _geometry(shape, n, center, ax, ay, wet, p)
    use, triangle, area, distance, faces = _legs(
        n, p, wet, ax, ay, triangle, large & (shape == "diamond")
    )
    p = p[use]
    fitted = [
        flux._sample(shape, n, center, field, axis, *(z[face] for z in pieces[axis]))
        if len(p)
        else np.empty(0)
        for axis, face in enumerate(faces)
    ]
    values = _forces(p, wet, triangle, area, distance, u[faces[0]], v[faces[1]])
    reference = _forces(p, wet, triangle, area, distance, *fitted)
    values.update({"ref_" + key: value for key, value in reference.items()})
    start = math.sqrt(2) * abs(p[:, 2] - center) - area / 2
    weights = {"all": np.ones_like(area)}
    for suffix, radius in (("2", 2 / n), ("16", 1 / 16)):
        part = np.clip((radius - start) / area, 0.0, 1.0)
        weights["outer" + suffix] = part
        weights["rest" + suffix] = 1 - part
    result = {}
    for kind, mask in (("triangle", triangle), ("corner", ~triangle)):
        for region, fraction in weights.items():
            weight = fraction * mask
            row = dict(count=int((weight > 0).sum()), area_m2=float(area @ weight))
            row.update({key: float(weight @ value) for key, value in values.items()})
            if not all(map(math.isfinite, row.values())):
                raise ValueError("Nonfinite viscous proxy")
            result[kind + "_" + region] = row
    return result
