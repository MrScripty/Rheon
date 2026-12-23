"""Horizontal cosine modes and independent vertical tridiagonal solves."""

import numpy as np
from scipy.fft import dctn, idctn


def solve(fixture):
    n = fixture.n
    layers = fixture.density[0, 0]
    if not np.all(fixture.density == layers):
        raise ValueError("transform requires horizontally uniform density")

    h = 1 / n
    eigen = 4 * np.sin(np.pi * np.arange(n) / (2 * n)) ** 2
    horizontal = eigen[:, None] + eigen[None, :]
    # Store horizontal planes contiguously for batched Thomas elimination.
    rhs = np.ascontiguousarray(
        np.moveaxis(dctn(fixture.rhs, axes=(0, 1), norm="ortho"), 2, 0)
    )
    upper = np.empty_like(rhs)
    face = np.zeros(n + 1)
    face[1:-1] = 2 * h / (layers[1:] + layers[:-1])
    for k in range(n):
        diagonal = (h / layers[k]) * horizontal + face[k] + face[k + 1]
        if k:
            diagonal += face[k] * upper[k - 1]
            rhs[k] += face[k] * rhs[k - 1]
        else:
            # Pin one equation of the constant horizontal mode. Compatibility
            # and the omitted equation are checked on the reconstructed grid.
            diagonal[0, 0] = 1.0
            rhs[0, 0, 0] = 0.0
        upper[k] = -face[k + 1] / diagonal
        rhs[k] /= diagonal
        if k == 0:
            upper[0, 0, 0] = 0.0
    for k in reversed(range(n - 1)):
        rhs[k] -= upper[k] * rhs[k + 1]
    pressure = idctn(np.moveaxis(rhs, 0, 2), axes=(0, 1), norm="ortho")
    return pressure, {"vertical_systems": n * n}
