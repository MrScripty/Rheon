"""Complementary fitted fields for a localized unit acceleration.

For b = e_d on the source and zero elsewhere, approximate the orthogonal
split b = grad r + T. The Q1 potential vanishes on the outlet. The RT0
flow has no normal component on walls or the inlet, with a free outlet.
Both fields use the supplied Z extent without symmetry doubling.
"""

import numpy as np
from scipy.sparse.csgraph import breadth_first_order

from bracket_inertia import solve
import bracket_inertia_flux as rt
import bracket_inertia_potential as q1


def _potential(edges, widths, fluid, d, mask):
    active = q1._nodes(fluid)
    values = np.zeros(active.shape)
    # Integrate the derivative exactly by the two face traces. Each of
    # the four bilinear basis functions on a face integrates to area/4.
    area = np.expand_dims(rt._areas(widths, d), d)
    weight = mask * (area / 4)
    load = np.zeros_like(values)
    for corner in q1._CORNERS:
        load[q1._window(corner, fluid.shape)] += weight if corner[d] else -weight
    rhs = load[active]
    if rhs.any():
        matrix = q1._stiffness(widths, fluid, active)
        values[active] = solve(
            matrix, rhs, auxiliary=lambda: q1.auxiliary(edges, fluid)
        )
    if not np.isfinite(values).all():
        raise ArithmeticError("Nonfinite dual potential")
    return values


def _source(widths, fluid, d, mask):
    # Average b over the two adjacent half cells along each open link.
    # The factor 1/2 cancels between the integral and the distance.
    wet = np.moveaxis(fluid, d, 0)
    h = widths[d][:, None, None]
    lengths = h * np.moveaxis(mask, d, 0)
    area = rt._areas(widths, d)
    q = rt._faces(fluid.shape)
    normal = np.moveaxis(q[d], d, 0)
    average = (lengths[:-1] + lengths[1:]) / (h[:-1] + h[1:])
    normal[1:-1] = area * average * (wet[:-1] & wet[1:])
    if d == 0:
        normal[-1] = area * mask[-1]
    return q


def _flux(edges, widths, fluid, d, mask):
    faces = _source(widths, fluid, d, mask)
    # The divergence of the pressure contribution is A*r. The shared
    # trial constructor also inserts a unit inlet which is absent here.
    rhs = -rt._imbalance(faces)[fluid]
    if not rhs.any():
        return faces
    matrix, _, outlet = rt._system(widths, fluid)
    pressure = solve(matrix, rhs)
    gradient = rt._trial(widths, fluid, pressure)
    gradient[0][0] = 0.0
    for q, g in zip(faces, gradient):
        q += g
    # Remove residuals by wet paths only. On the bracket use the clear
    # bottom layer to route them to the outlet, including on graded grids.
    residual = rt._imbalance(faces)
    delta = rt._faces(fluid.shape)
    split = int(np.searchsorted(edges[2], 0.5))
    if rt._column_routes(fluid, split):
        rt._correct_columns(residual, delta, split)
    else:
        tree = breadth_first_order(matrix, outlet)
        rt._correct_tree(residual, delta, fluid, tree)
    for q, correction in zip(faces, delta):
        q += correction
    if not (
        np.max(abs(rt._imbalance(faces))) <= 1e-13 and abs(faces[0][-1].sum()) <= 1e-12
    ):
        raise ArithmeticError("Unbalanced dual flux")
    return faces


def dual(edges, fluid, d, mask):
    """Return XYZ nodal potential and signed, face-integrated fluxes in m².

    The source is +X (d=0) or +Y (d=1) in every selected wet cell.
    Inactive potential nodes and blocked normal fluxes are exactly zero.
    """
    fluid, mask = np.asarray(fluid), np.asarray(mask)
    widths = q1._widths(edges, fluid)
    if isinstance(d, bool) or not isinstance(d, (int, np.integer)) or d not in (0, 1):
        raise ValueError("Expected source direction 0 or 1")
    if mask.dtype != bool or mask.shape != fluid.shape or np.any(mask & ~fluid):
        raise ValueError("Expected a boolean source mask contained in fluid")
    r = _potential(edges, widths, fluid, d, mask)
    return r, _flux(edges, widths, fluid, d, mask)
