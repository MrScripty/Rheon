"""Integrate fitted +X wall loads in the same physical bands as bracket_power."""

import math
from itertools import product

import numpy as np

from bracket_edge_regions import REGIONS, _region, _split
from bracket_inertia_flux import _grid
from bracket_patches import AREAS, CAP, DEPTH, FACES


_BAND_M = 1 / 32
_MU_PA_S = 0.001


def _bracket(edges, fluid):
    axes, widths = _grid(edges, fluid)
    # Keep region coordinates as Python floats. The classifier counts how
    # many directions are near a wall using sums of Boolean comparisons.
    axes = tuple(a.astype(float, copy=False).tolist() for a in axes)
    if axes[2][-1] != 0.5:
        raise ValueError("Expected the lower half of the duct")
    if any(plane not in axes[d] for d, _, plane in FACES if plane <= axes[d][-1]):
        raise ValueError("Grid must contain every bracket plane")
    expected = np.ones_like(fluid)
    cap = axes[2].index(DEPTH[0])
    for (x0, x1), (y0, y1) in CAP:
        i0, i1 = axes[0].index(x0), axes[0].index(x1)
        j0, j1 = axes[1].index(y0), axes[1].index(y1)
        expected[i0:i1, j0:j1, cap:] = False
    if not np.array_equal(fluid, expected):
        raise ValueError("Fluid mask does not match the fitted bracket")
    return axes, widths


def _pieces(axes, d, bounds):
    """Split the physical span at both grid lines and edge band limits."""
    axis = axes[d]
    start, end = bounds
    for i in range(axis.index(start), axis.index(min(end, axis[-1]))):
        for centre, width in _split(axis[i], axis[i + 1], d, _BAND_M):
            yield i, centre, width


def _stress(d, sign, cell, h, fluid, ux, p):
    i, j, k = cell
    if d != 0:
        # The two staggered samples each act over half the panel. Both
        # lie half a wet cell from the stationary tangential wall.
        shear = _MU_PA_S * (ux[i, j, k] + ux[i + 1, j, k]) / h[d][cell[d]]
        return 0.0, shear, 0.0

    # Positive pressure acts opposite the solid's outward normal. Extend
    # the slope between the two nearest wet centres to the actual plane.
    surface = centre = p[i, j, k]
    other = i + sign
    if 0 <= other < len(h[0]) and fluid[other, j, k]:
        ratio = h[0][i] / (h[0][i] + h[0][other])
        surface += (centre - p[other, j, k]) * ratio
    return -sign * surface, 0.0, -sign * centre


def _loads(tiles):
    area, pressure, shear, centre = (math.fsum(t[i] for t in tiles) for i in range(4))
    return dict(
        area_m2=area,
        pressure_n=pressure,
        shear_n=shear,
        drag_n=pressure + shear,
        cell_pressure_n=centre,
    )


def _sum(groups):
    return {key: math.fsum(g[key] for g in groups) for key in groups[0]}


def summarize(edges, fluid, ux, p):
    """Report full-bracket loads from lower-half stage X speeds and cell pressure.

    The wall tractions are linear in the two fields at fixed viscosity. Window
    means must use the same time weights for both fields. Each fitted panel
    carries a uniform traction when split across several bands.
    """
    fluid, ux, p = map(np.asarray, (fluid, ux, p))
    axes, h = _bracket(edges, fluid)
    nx, ny, nz = fluid.shape
    for label, field, shape in (("ux", ux, (nx + 1, ny, nz)), ("p", p, fluid.shape)):
        if (
            field.shape != shape
            or field.dtype.kind not in "iuf"
            or not np.isfinite(field).all()
        ):
            raise ValueError(f"Expected finite {label} with shape {shape}")
    ux, p = (a.astype(float, copy=False) for a in (ux, p))

    groups = {}
    for (d, sign, plane), (face, rectangles) in FACES.items():
        # The two caps have identical loads but separate labels. Reflect
        # the Z span of vertical walls within their own face and region.
        wet = (
            axes[2].index(DEPTH[0]) - 1
            if d == 2
            else axes[d].index(plane) - int(sign < 0)
        )
        u, v = (a for a in range(3) if a != d)
        tiles = {r: [] for r in REGIONS}
        for a, b in rectangles:
            for (i, s, ds), (j, t, dt) in product(
                _pieces(axes, u, a), _pieces(axes, v, b)
            ):
                point = [s, t]
                point.insert(d, plane)
                region = _region(*point, _BAND_M)
                cell = [i, j]
                cell.insert(d, wet)
                pressure, shear, centre = _stress(d, sign, cell, h, fluid, ux, p)
                area = ds * dt * (1 if d == 2 else 2)
                tiles[region].append(
                    (area, pressure * area, shear * area, centre * area)
                )
        groups[face] = {r: _loads(parts) for r, parts in tiles.items()}
    return dict(
        by_face={f: _sum(list(row.values())) for f, row in groups.items()},
        by_region={r: _sum([groups[f][r] for f in AREAS]) for r in REGIONS},
        by_face_region=groups,
    )
