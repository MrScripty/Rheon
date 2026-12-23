"""Solenoidal trial velocity for the bracket's unit inlet flow.

The harmonic potential minimizes kinetic energy among divergence-free
flows with the given inlet and insulating walls. The outlet flux is free.
A conservative Raviart–Thomas field on fitted boxes therefore gives an
upper bound by integrating its squared norm. All integrals cover just the
supplied Z interval, with no symmetry multiplier or density factor.
The bound holds in exact arithmetic. The diagnostics quantify floating
point flux defects without enclosing the rounding error in the integral.
"""

import math

import numpy as np
from scipy import sparse


def _areas(widths, axis):
    """Area perpendicular to axis, in the order of the other two axes."""
    return np.multiply.outer(*(h for d, h in enumerate(widths) if d != axis))


def _conductance(widths, axis):
    h = widths[axis]
    centres = 0.5 * (h[:-1] + h[1:])
    return _areas(widths, axis) / centres[:, None, None]


def _system(widths, fluid):
    """Two-point finite volume fluxes with zero outlet potential."""
    n = np.count_nonzero(fluid)
    index = np.full(fluid.shape, -1, np.int32)
    index[fluid] = np.arange(n, dtype=np.int32)
    diagonal = np.zeros(n)
    upper = sparse.csr_matrix((n, n))
    for d in range(3):
        cells = np.moveaxis(index, d, 0)
        active = (cells[:-1] >= 0) & (cells[1:] >= 0)
        low, high = cells[:-1][active], cells[1:][active]
        weight = _conductance(widths, d)[active]
        # Each index occurs at most once per side in this direction.
        diagonal[low] += weight
        diagonal[high] += weight
        upper += sparse.csr_matrix((-weight, (low, high)), shape=(n, n))
    area = _areas(widths, 0)
    source = np.zeros(n)
    source[index[0]] = area
    outlet = index[-1][fluid[-1]]
    diagonal[outlet] += 2 * area[fluid[-1]] / widths[0][-1]
    matrix = upper + upper.T + sparse.diags(diagonal, format="csr")
    return matrix, source, int(outlet[0])


def _faces(shape):
    return tuple(
        np.zeros(tuple(n + (a == d) for a, n in enumerate(shape))) for d in range(3)
    )


def _trial(widths, fluid, pressure):
    p = np.zeros(fluid.shape)
    p[fluid] = pressure
    faces = _faces(fluid.shape)
    for d in range(3):
        q = np.moveaxis(faces[d], d, 0)
        u = np.moveaxis(p, d, 0)
        wet = np.moveaxis(fluid, d, 0)
        q[1:-1] = (u[:-1] - u[1:]) * _conductance(widths, d)
        q[1:-1][~(wet[:-1] & wet[1:])] = 0.0
    faces[0][0] = _areas(widths, 0)
    faces[0][-1] = faces[0][0] * p[-1] * (2 / widths[0][-1])
    return faces


def _imbalance(faces):
    result = np.diff(faces[0], axis=0)
    for d in (1, 2):
        result += np.diff(faces[d], axis=d)
    return result


def _column_routes(fluid, split):
    # From either outside Z plane, a bracket column remains wet up to
    # its first solid cell. Both outside planes are clear to the outlet.
    bottom = fluid[:, :, :split]
    top = fluid[:, :, split:]
    return (
        bottom[:, :, 0].all()
        and not np.any(bottom[:, :, 1:] & ~bottom[:, :, :-1])
        and (
            not top.size
            or (top[:, :, -1].all() and not np.any(top[:, :, :-1] & ~top[:, :, 1:]))
        )
    )


def _correct_columns(residual, delta, split):
    # Drain residuals away from the symmetry plane to the outermost wet
    # layer. The accumulated residual on that layer then exits along X.
    dx, _, dz = delta
    nz = residual.shape[2]
    for k in range(split - 1, 0, -1):
        dz[:, :, k] = residual[:, :, k]
        residual[:, :, k - 1] += residual[:, :, k]
    dx[1:, :, 0] = -np.cumsum(residual[:, :, 0], axis=0)
    if split < nz:
        for k in range(split, nz - 1):
            dz[:, :, k + 1] = -residual[:, :, k]
            residual[:, :, k + 1] += residual[:, :, k]
        dx[1:, :, -1] = -np.cumsum(residual[:, :, -1], axis=0)


def _correct_tree(residual, delta, fluid, tree):
    """General connected mask. Each child passes its net defect to its parent."""
    order, parent = tree
    cells = np.flatnonzero(fluid)
    balances = residual[fluid]
    for child in order[:0:-1]:
        balances[parent[child]] += balances[child]
    child = order[1:]
    here, there = cells[child], cells[parent[child]]
    # The common face is the low face of the cell with higher index.
    ends = np.unravel_index(np.maximum(here, there), fluid.shape)
    direction = np.abs(here - there)
    change = np.where(here < there, -balances[child], balances[child])
    for d, face in enumerate(delta):
        if fluid.shape[d] > 1:
            select = direction == math.prod(fluid.shape[d + 1 :])
            face[tuple(i[select] for i in ends)] = change[select]
    root = order[0]
    _, j, k = np.unravel_index(cells[root], fluid.shape)
    delta[0][-1, j, k] = -balances[root]


def _energy(widths, faces):
    # RT0 has constant normal velocity on each face. Its linear extension
    # between two opposite faces has mean square midpoint² + jump²/12.
    total = 0.0
    for d, face in enumerate(faces):
        area = _areas(widths, d)
        normal = np.moveaxis(face, d, 0) / area
        mean_square = (0.5 * (normal[:-1] + normal[1:])) ** 2
        mean_square += np.diff(normal, axis=0) ** 2 / 12
        total += np.sum(mean_square * area * widths[d][:, None, None])
    return float(total)


def _grid(edges, fluid):
    axes = tuple(np.asarray(axis) for axis in edges)
    if len(axes) != 3 or any(
        x.ndim != 1 or x.size < 2 or x.dtype.kind not in "iuf" for x in axes
    ):
        raise ValueError("Expected three real grid axes")
    widths = tuple(np.diff(x.astype(float, copy=False)) for x in axes)
    for x, h, ends in zip(axes, widths, ((1.0,), (1.0,), (0.5, 1.0)), strict=True):
        if x[0] != 0 or x[-1] not in ends or not np.all(np.isfinite(h) & (h > 0)):
            raise ValueError(
                "Expected increasing unit-box edges with half or full Z extent"
            )
    if fluid.dtype != bool or fluid.shape != tuple(map(len, widths)):
        raise ValueError("Expected a boolean fluid cell mask matching the grid")
    if not fluid[0].all() or not fluid[-1].any():
        raise ValueError("Expected a clear inlet and at least one open outlet face")
    return axes, widths


def flux(edges, fluid, solve, *, observer=None):
    """Return the excess energy bound and balance diagnostics for one grid.

    solve(A, b) receives a CSR positive definite matrix on fluid cells in
    XYZ array order (Z fastest). Its residual affects tightness. The final
    correction enforces conservation even with an approximate solve.
    observer(faces) receives signed integrated fluxes in square metres,
    positive along each axis, including exterior faces and zeros on solids.
    """
    fluid = np.asarray(fluid)
    edges, widths = _grid(edges, fluid)
    matrix, rhs, outlet = _system(widths, fluid)
    split = int(np.searchsorted(edges[2], 0.5))
    tree = None
    if not _column_routes(fluid, split):
        tree = sparse.csgraph.breadth_first_order(matrix, outlet)
        if tree[0].size != rhs.size:
            raise ValueError("Expected one connected fluid domain")
    pressure = np.asarray(solve(matrix, rhs))
    if (
        pressure.shape != rhs.shape
        or pressure.dtype.kind not in "iuf"
        or not np.isfinite(pressure).all()
    ):
        raise ValueError("Expected a finite real potential per fluid cell")
    del matrix, rhs
    faces = _trial(widths, fluid, pressure)
    del pressure
    residual = _imbalance(faces)
    initial = float(np.max(np.abs(residual)))
    correction = _faces(fluid.shape)
    if tree is None:
        _correct_columns(residual, correction, split)
    else:
        _correct_tree(residual, correction, fluid, tree)
    del residual, tree
    for q, dq in zip(faces, correction, strict=True):
        q += dq
    energy = _energy(widths, faces)
    inlet = float(edges[1][-1] * edges[2][-1])
    result = dict(
        upper_m3=energy - inlet * float(edges[0][-1]),
        energy_m3=energy,
        max_imbalance_m2=float(np.max(np.abs(_imbalance(faces)))),
        initial_max_imbalance_m2=initial,
        max_correction_m2=max(float(np.max(np.abs(dq))) for dq in correction),
        correction_energy_m3=_energy(widths, correction),
        outlet_error_m2=abs(float(np.sum(faces[0][-1])) - inlet),
    )
    if not all(map(math.isfinite, result.values())):
        raise ValueError("Nonfinite trial flux or energy")
    del correction
    if observer is not None:
        observer(faces)
    return result
