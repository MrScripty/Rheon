"""Integrate the two admissible inlet fields against a second fitted mesh.

The trial velocity in a source problem has either a constant derivative
along its component and bilinear tangential variation (gradient), or
linear variation only along its component (RT0). Keep exactly those
five moments per component. Never interpolate across the solid.
"""

from itertools import product

import numpy as np
from scipy.sparse import csr_matrix

from bracket_inertia_recovery import _ends


def _cross(a, b):
    """Integrals of source and inlet Legendre modes on each overlap in 1D."""
    split = np.union1d(a, b)
    h = np.diff(split)
    i = np.searchsorted(a, split[:-1], side="right") - 1
    j = np.searchsorted(b, split[:-1], side="right") - 1
    samples = split[:-1] + h * (0.5 + np.array([[-1.0], [1.0]]) / np.sqrt(12.0))
    u = 2 * (samples - a[i]) / np.diff(a)[i] - 1
    v = 2 * (samples - b[j]) / np.diff(b)[j] - 1
    shape = (len(a) - 1, len(b) - 1)
    return {
        (m, n): csr_matrix((h * np.mean(u**m * p, axis=0), (i, j)), shape=shape)
        for m in range(2)
        for n, p in enumerate((1, v, (3 * v**2 - 1) / 2))
    }


def _apply(matrix, a, d):
    field = np.moveaxis(a, d, 0)
    mapped = matrix @ field.reshape(field.shape[0], -1)
    return np.moveaxis(mapped.reshape((matrix.shape[0], *field.shape[1:])), 0, d)


def _unit(d):
    return tuple(int(k == d) for k in range(3))


class Moments:
    """Tensor integrals of the inlet velocity midpoint field in each dual cell."""

    def __init__(self, dual, inlet):
        self.widths = np.ix_(*(np.diff(axis) for axis in inlet))
        self.maps = [_cross(a, b) for a, b in zip(dual, inlet, strict=True)]
        self.values = [
            {
                j: np.zeros(tuple(len(axis) - 1 for axis in dual))
                for j in product(range(2), repeat=3)
                if j[d] == 0 or j == _unit(d)
            }
            for d in range(3)
        ]

    def add(self, d, mode, coeff):
        for j in (0, 1):
            first = _apply(self.maps[0][j, mode[0]], coeff, 0)
            for k in (0, 1):
                if (j, k, 0) not in self.values[d]:
                    continue
                second = _apply(self.maps[1][k, mode[1]], first, 1)
                for kz in (0, 1):
                    if (j, k, kz) in self.values[d]:
                        self.values[d][j, k, kz] += _apply(
                            self.maps[2][kz, mode[2]], second, 2
                        )

    def potential(self, base, extra, scale):
        # Half the negative gradient, with P1'=2 and P2'=6 P1.
        for mode in sorted(base.keys() | extra.keys()):
            for d, n in enumerate(mode):
                if n:
                    c = base.get(mode, 0.0) + scale * extra.get(mode, 0.0)
                    self.add(
                        d,
                        mode[:d] + (n - 1,) + mode[d + 1 :],
                        -(1 if n == 1 else 3) * c / self.widths[d],
                    )

    def flux(self, normal, slopes, bubble, scale):
        for d, v in enumerate(normal):
            lo, hi = _ends(v, d)
            self.add(d, (0, 0, 0), (lo + hi) * 0.25 - 0.5 * scale * bubble[d])
            self.add(d, _unit(d), (hi - lo) * 0.25)
            self.add(d, tuple(2 * x for x in _unit(d)), 0.5 * scale * bubble[d])
            for (axis, k), s in slopes.items():
                if d == axis:
                    a, b = _ends(s, d)
                    self.add(d, _unit(k), scale * 0.25 * (a + b))
                    self.add(
                        d,
                        tuple(int(x in (d, k)) for x in range(3)),
                        scale * 0.25 * (b - a),
                    )
