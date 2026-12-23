"""Conforming trilinear pressure trial on a fitted open duct.

With unit outward derivative at x=0, zero trace at x=1 and no flux
elsewhere, the exact potential p satisfies

    integral grad(p) dot grad(v) = integral_inlet v.

For every conforming trial q, twice the inlet integral minus the gradient
energy equals integral_inlet p minus the squared gradient error. This
gives a variational lower bound even with an incomplete linear solve.
The floating-point results do not include a roundoff enclosure.
"""

from itertools import product
import math

import numpy as np
from scipy.ndimage import label
from scipy.sparse import csr_matrix, diags


_CORNERS = tuple(product(range(2), repeat=3))


def _widths(edges, fluid):
    if len(edges) != 3:
        raise ValueError("expected three axes in XYZ order")
    widths = []
    for axis, end in zip(edges, ((1,), (1,), (0.5, 1))):
        axis = np.asarray(axis)
        if axis.ndim != 1 or axis.size < 2 or axis.dtype.kind not in "iuf":
            raise ValueError("expected one-dimensional real grid edges")
        h = np.diff(axis.astype(float, copy=False))
        if not np.all(np.isfinite(h) & (h > 0)):
            raise ValueError("grid edges must be finite and strictly increasing")
        if axis[0] != 0 or axis[-1] not in end:
            raise ValueError("expected a unit duct or its lower Z half")
        widths.append(h)
    if fluid.shape != tuple(map(len, widths)) or fluid.dtype != bool:
        raise ValueError("expected a boolean fluid mask matching the XYZ cells")
    if not fluid[0].all() or not fluid[-1].all():
        raise ValueError("inlet and outlet layers must be fluid")
    if label(fluid)[1] != 1:
        raise ValueError("fluid cells must form one face-connected region")
    return widths


def _nodes(fluid):
    """Number only fluid corners outside the homogeneous Dirichlet plane."""
    active = np.zeros(tuple(n + 1 for n in fluid.shape), dtype=bool)
    for corner in _CORNERS:
        active[_window(corner, fluid.shape)] |= fluid
    active[-1] = False
    return active


def _window(corner, shape):
    return tuple(slice(i, i + n) for i, n in zip(corner, shape))


def auxiliary(edges, fluid):
    """Auxiliary edge stencil using endpoint quadrature in tangential directions.

    The exact trilinear stiffness can have positive off-diagonal entries
    on strongly graded meshes. Use this graph only to precondition it.
    """
    active = _nodes(fluid)
    widths = _widths(edges, fluid)
    nodes = np.full(active.shape, -1, dtype=np.int32)
    count = int(active.sum())
    nodes[active] = np.arange(count, dtype=np.int32)
    h = np.ix_(*widths)
    diag = np.zeros(count)
    upper = csr_matrix((count, count))
    for d in range(3):
        edges = np.zeros_like(np.moveaxis(active, d, 0)[:-1], dtype=float)
        weight = np.moveaxis(fluid * h[d - 1] * h[d - 2] / (4 * h[d]), d, 0)
        for i, j in product(range(2), repeat=2):
            edges[:, i : i + weight.shape[1], j : j + weight.shape[2]] += weight
        ends = np.moveaxis(nodes, d, 0)
        mask = edges > 0
        lo, hi = ends[:-1][mask], ends[1:][mask]
        w = edges[mask]
        diag[lo] += w
        free = hi >= 0
        diag[hi[free]] += w[free]
        upper += csr_matrix((-w[free], (lo[free], hi[free])), shape=upper.shape)
    return upper + upper.T + diags(diag, format="csr")


def _stiffness(widths, fluid, active):
    """Assemble one 27-entry stencil per unknown, dropping empty slots."""
    count = int(active.sum())
    if 27 * count > np.iinfo(np.int32).max:
        raise ValueError("grid exceeds 32-bit CSR stencil capacity")
    indices = np.cumsum(active, dtype=np.int32).reshape(active.shape) - 1
    nodes = {c: indices[_window(c, fluid.shape)][fluid] for c in _CORNERS}
    interior = int(fluid[:-1].sum())
    data = np.zeros((count, 27))
    columns = np.zeros((count, 27), dtype=np.int32)

    # The 1D stiffness is (+1 or -1)/h and the mass is h*(2 or 1)/6.
    # Each directional term uses the mass on both transverse axes.
    dx, dy, dz = np.ix_(*widths)
    factors = [
        (a * b / h / 36)[fluid]
        for h, a, b in ((dx, dy, dz), (dy, dz, dx), (dz, dx, dy))
    ]
    for flip in _CORNERS:
        # flip identifies which coordinates differ between two corners.
        mass = [1 if bit else 2 for bit in flip]
        weight = sum(
            (-1 if flip[d] else 1) * mass[d - 1] * mass[d - 2] * f
            for d, f in enumerate(factors)
        )
        for a in _CORNERS:
            b = tuple(i ^ j for i, j in zip(a, flip))
            slot = 13 + sum((j - i) * s for i, j, s in zip(a, b, (9, 3, 1)))
            # C order places outlet cells last. At a fixed corner each
            # element visits a distinct row. Shared edges revisit the
            # same row and slot on a different corner pass.
            end = interior if a[0] or b[0] else len(weight)
            rows = nodes[a][:end]
            data[rows, slot] += weight[:end]
            columns[rows, slot] = nodes[b][:end]
    offsets = np.arange(count + 1, dtype=np.int32) * 27
    matrix = csr_matrix((data.ravel(), columns.ravel(), offsets), shape=(count, count))
    matrix.eliminate_zeros()
    if not np.isfinite(matrix.data).all() or not np.all(matrix.diagonal() > 0):
        raise ValueError("invalid stiffness coefficients")
    return matrix


def _area_weights(h):
    # Integral of each piecewise linear trace basis on an inlet axis.
    return (np.r_[0, h] + np.r_[h, 0]) / 2


def _energy(values, widths, fluid):
    """Integrate squared derivatives directly, avoiding matrix cancellation."""
    dx, dy, dz = np.ix_(*widths)
    volume = dx * dy * dz * fluid
    total = 0.0
    for axis, h in enumerate(widths):
        # Each derivative is bilinear across the two transverse axes.
        # Its four coefficients in coordinates on [-1, 1]^2 have
        # orthogonal basis functions with mean squares 1, 1/3, 1/3, 1/9.
        g = np.diff(np.moveaxis(values, axis, 0), axis=0) / h[:, None, None]
        mean = (g[:, 1:] + g[:, :-1]) / 2
        slope = (g[:, 1:] - g[:, :-1]) / 2
        squared = (
            (mean[:, :, 1:] + mean[:, :, :-1]) ** 2
            + (mean[:, :, 1:] - mean[:, :, :-1]) ** 2 / 3
            + (slope[:, :, 1:] + slope[:, :, :-1]) ** 2 / 3
            + (slope[:, :, 1:] - slope[:, :, :-1]) ** 2 / 9
        ) / 4
        total += float(np.sum(squared * np.moveaxis(volume, axis, 0)))
    return total


def potential(edges, fluid, solve, *, observer=None):
    """Return the lower excess over the empty duct on the supplied domain.

    solve(A, b) receives the reduced SPD CSR matrix and unit inlet flux
    load in XYZ C order. It returns a dense vector of free nodal values.
    If supplied, observer receives the full XYZ array with zero outlet
    and inactive values. No symmetry multiplier is applied.
    """
    fluid = np.asarray(fluid)
    widths = _widths(edges, fluid)
    active = _nodes(fluid)
    matrix = _stiffness(widths, fluid, active)
    inlet_weights = np.outer(_area_weights(widths[1]), _area_weights(widths[2]))
    rhs = np.zeros(matrix.shape[0])
    rhs[: inlet_weights.size] = inlet_weights.ravel()
    trial = np.asarray(solve(matrix, rhs))
    if (
        trial.shape != rhs.shape
        or trial.dtype.kind not in "iuf"
        or not np.isfinite(trial).all()
    ):
        raise ValueError("expected a finite real potential per free node")
    del matrix
    values = np.zeros(active.shape)
    values[active] = trial
    inlet = float(np.sum(inlet_weights * values[0]))
    energy = _energy(values, widths, fluid)
    baseline = math.prod(float(axis[-1]) for axis in edges)
    lower = 2 * inlet - energy - baseline
    if not all(map(math.isfinite, (inlet, energy, lower))):
        raise ValueError("non-finite potential integral")
    if observer is not None:
        observer(values)
    return {"lower_m3": lower, "inlet_m3": inlet, "energy_m3": energy}
