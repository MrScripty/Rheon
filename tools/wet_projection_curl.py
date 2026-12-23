"""Independent aperture fluxes for starting the sealed bracket from rest.

Integrate the prescribed vector potential along grid edges and sum the
circulation around each face. The potential vanishes on all bracket
walls. Portions of the edges in solid material can therefore be removed
without adding any line integrals along the new cut boundary.
"""

import numpy as np


def edge_integrals(n, shift, axis):
    """Integrate the axial component on fluid portions of each edge."""
    # Integer hundredths of a cell keep coincident planes exact.
    offset = int(100 * shift)
    xwall = n * np.array([21, 42, 79]) + offset
    ywall = n * np.array([21, 42, 79])
    zwall = n * np.array([28, 72])
    scale = 100 * n
    roots = [np.r_[0, walls, scale] for walls in (xwall, ywall, zwall)]
    nodes = np.arange(n + 1) * 100
    starts = [nodes] * 3
    ends = np.unique(np.r_[nodes, roots[axis]])
    lo, hi = ends[:-1], ends[1:]
    starts[axis] = (lo + hi) / 2
    x, y, z = np.ix_(*starts)
    inside = (
        (x >= xwall[0]) & (x <= xwall[2])
        & (y >= ywall[0]) & (y <= ywall[2])
        & ((x <= xwall[1]) | (y <= ywall[1]))
        & (z >= zwall[0]) & (z <= zwall[1])
    )

    def factor(d, q):
        return np.prod(((q[..., None] - roots[d]) / scale) ** 2, axis=-1)

    # Six Gauss points integrate the polynomial of degree at most ten.
    points, weights = np.polynomial.legendre.leggauss(6)
    half = (hi - lo) / 2
    q = starts[axis][:, None] + half[:, None] * points
    factors = [factor(d, nodes) for d in range(3)]
    factors[axis] = (factor(axis, q) @ weights) * (half / scale)
    a, b, c = np.ix_(*factors)
    parts = np.where(inside, 0.0, a * b * c)
    integrated = np.add.reduceat(parts, np.searchsorted(lo, nodes[:-1]), axis=axis)
    return integrated * (3e10 * (0.8, -0.6, 1.0)[axis])


def fluxes(n, shift):
    """Return the three physical face flux arrays in m³/s including ends."""
    edges = [edge_integrals(n, shift, i) for i in range(3)]
    for i in range(3):
        j, k = (i + 1) % 3, (i + 2) % 3
        yield np.diff(edges[k], axis=j) - np.diff(edges[j], axis=k)


def velocities(n, shift, axes):
    """Convert flux to speed in sparse incidence order on each axis."""
    fields = []
    for i, field in enumerate(fluxes(n, shift)):
        area = axes[i].opening
        interior = np.moveaxis(field, i, -1).reshape(-1, n + 1)[:, 1:-1]
        if np.any(interior[area == 0]):
            raise ValueError("Nonzero circulation on a closed face")
        fields.append(n**2 * interior[area > 0] / area[area > 0])
    return np.concatenate(fields)
