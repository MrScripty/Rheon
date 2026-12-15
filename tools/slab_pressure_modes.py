"""Project exact pressure gradients on a periodic 2D slab, per unit depth.

    OPENBLAS_NUM_THREADS=1 python3 -B tools/slab_pressure_modes.py > modes.csv

The unit box is periodic. Each amplitude occupies one coarse Y strip.
A translation of one strip multiplies it by exp(2 pi i ky H). Pressure
is in Pa at density 1 kg/m³. The acceleration of the exact projected
solution vanishes. Solve the coupled linear system directly, without an
outer iteration or a time step. No wall, advection or viscosity is present.
"""

import csv
from dataclasses import dataclass
import math
import sys

import numpy as np


METHODS = (
    "uniform",
    "coarse",
    "cycle",
    "span",
    "slope",
    "normal",
    "axes",
    "tangent",
    "coupled",
    "all",
    "matched",
)
INITIAL = ((1, 1), (1, 2), (2, 1), (0, 1), (0, 2), (-2, 1))
HOLDOUT = ((0, 3), (1, 3), (3, 1), (2, 3), (3, 2), (3, 3))
WAVES = INITIAL + HOLDOUT


@dataclass(frozen=True)
class Strip:
    # Cell and face indices. A layer contains two cells on the fine grid.
    width: float
    cells: slice
    left: slice
    top: slice


def layers(n, method):
    if method not in METHODS or n < 16 or n % 8:
        raise ValueError("Expected a known method and a multiple of eight from 16")
    count = {"coarse": [1] * (n // 2), "uniform": [2] * n}.get(
        method, [1] * (n // 8) + [2] * (n // 2) + [1] * (n // 8)
    )
    nx = [max(count[i - 1], k) for i, k in enumerate(count)]
    i, j, offset = 0, 0, sum(nx)
    result = []
    for k, a in zip(count, nx, strict=True):
        result.append(
            Strip(
                2 / (n * k),
                slice(i, i + k),
                slice(j, j + a),
                slice(offset + i, offset + i + k),
            )
        )
        i += k
        j += a
    return result


def matrices(n, ky, method):
    grid = layers(n, method)
    if ky == 0 or abs(ky) >= n // 4:
        raise ValueError("Use a nonzero transverse harmonic below coarse Nyquist")
    h, big = 1 / n, 2 / n
    z = np.exp(2j * math.pi * ky * big)
    cells, faces = grid[-1].cells.stop, grid[-1].top.stop
    div = np.zeros((cells, faces), complex)
    lift = np.eye(faces, dtype=complex)
    mass = np.zeros((faces, faces), complex)
    for i, right in enumerate(grid):
        left = grid[i - 1]
        x = right.left
        k = x.stop - x.start
        for side, sign in ((left, 1), (right, -1)):
            # A coarse control volume receives both parts of a split face.
            m = side.cells.stop - side.cells.start
            div[side.cells, x] = sign * (big / k) * np.eye(m).repeat(k // m, axis=1)
        mass[x, x] = (big / k) * (left.width + right.width) / 2 * np.eye(k)
        if left.width != right.width:
            # The map from paired to stored velocities also changes the
            # adjoint pressure gradient. Its input has two Y stripes.
            coarse, sign = (left, -1) if left.width == big else (right, 1)
            lift[coarse.top, x] = sign * (1 + z) / 16 * np.array([-1, 1])
        for a in range(right.cells.stop - right.cells.start):
            c, f = right.cells.start + a, right.top.start + a
            div[c, f] += right.width
            if c + 1 == right.cells.stop:
                div[right.cells.start, f] -= right.width * z.conjugate()
            else:
                div[c + 1, f] -= right.width
            mass[f, f] = right.width**2

    # Stored velocity masses include off-diagonal mean sharing on
    # each coarse X half cell. Remove only the coarse contribution
    # to the two-face difference, leaving the mean unchanged.
    stored = mass.copy()
    for i, layer in enumerate(grid):
        if grid[i - 1].width != layer.width:
            stored[layer.left, layer.left] -= h * h / 2 * np.array([[1, -1], [-1, 1]])
    if method == "cycle":
        mass = stored.copy()
    if method in ("normal", "axes", "coupled", "all", "matched"):
        for i, layer in enumerate(grid):
            if layer.width != big:
                continue
            # Subtract the outer product of a coarse cell's two mean
            # face differences. Each component acts on its own links.
            row = div[layer.cells.start].copy()
            row[grid[0].top.start :] = 0.0
            mass -= np.outer(row.conjugate(), row) / 8
            if method in ("axes", "all", "matched"):
                # In a uniform direction the quotient for cell averages
                # has leading error -(kH)^2/12. Matching fine spacing
                # removes (1-1/4)/12 = 1/16 of the second difference.
                factor = 1 / 16 if method == "matched" else 1 / 8
                mass[layer.top, layer.top] -= big**2 * abs(1 - z) ** 2 * factor
    if method in ("tangent", "coupled", "all", "matched"):
        # The returned stripe of a smooth pressure gradient shifts
        # the nearest coarse Y velocity by s H p_xy / 16. A symmetric
        # difference on adjacent exterior Y links has just this
        # endpoint term on an affine velocity and vanishes inside.
        for i, layer in enumerate(grid):
            left = grid[i - 1]
            if left.width == layer.width == big:
                a, b = left.top.start, layer.top.start
                mass[np.ix_([a, b], [a, b])] -= (
                    big**2 / 16 * np.array([[1, -1], [-1, 1]])
                )
    return div, lift, mass, stored


def operators(div, lift, mass, method):
    # Outward integrated divergence is minus the transpose of the
    # gradient times the velocity mass. 'slope' only changes the trace.
    gradient = -np.linalg.solve(mass, (div @ lift).conj().T)
    if method != "slope":
        gradient = lift @ gradient
    return div, gradient


def system(n, ky, method):
    """Integrated outward divergence D and positive pressure gradient G."""
    div, lift, mass, _ = matrices(n, ky, method)
    return operators(div, lift, mass, method)


def exact(n, kx, ky, method):
    """Unit-amplitude pressure cell averages and gradient face averages."""
    grid = layers(n, method)
    values = np.empty(grid[-1].cells.stop, complex)
    force = np.empty(grid[-1].top.stop, complex)
    areas = np.empty(len(values))
    x = 0.0

    def wave(a, b):
        return np.exp(2j * math.pi * (kx * a + ky * b))

    for layer in grid:
        w = layer.width
        for i in range(layer.cells.stop - layer.cells.start):
            y = (i + 0.5) * w - 1 / n
            cell = layer.cells.start + i
            values[cell] = wave(x + w / 2, y) * np.sinc(kx * w) * np.sinc(ky * w)
            areas[cell] = w * w
            force[layer.top.start + i] = (
                2j * math.pi * ky * wave(x + w / 2, y + w / 2) * np.sinc(kx * w)
            )
        dx = 2 / (n * (layer.left.stop - layer.left.start))
        for i in range(layer.left.stop - layer.left.start):
            y = (i + 0.5) * dx - 1 / n
            force[layer.left.start + i] = (
                2j * math.pi * kx * wave(x, y) * np.sinc(ky * dx)
            )
        x += w
    return values, force, areas


def measure(n, ky, method, harmonics):
    d, lift, mass, stored = matrices(n, ky, method)
    np.linalg.cholesky(mass)
    _, g = operators(d, lift, mass, method)
    if method != "slope":
        laplace = -d @ g
        if np.max(abs(laplace - laplace.conj().T)) > 1e-12:
            raise ValueError("Non-Hermitian paired pressure matrix")
        np.linalg.cholesky(laplace)
    data = [exact(n, kx, ky, method) for kx in harmonics]
    rhs = np.column_stack([f for _, f, _ in data])
    pressure = np.linalg.solve(d @ g, d @ rhs)
    projected = rhs - g @ pressure
    grid = layers(n, method)
    ends = [row.left for i, row in enumerate(grid) if row.width != grid[i - 1].width]
    for j, (ideal, force, area) in enumerate(data):

        def norm(a):
            # A nonzero harmonic below coarse Nyquist averages to 1/2
            # after taking the real part and squaring around the period.
            return math.sqrt(np.vdot(a, stored @ a).real * n / 4)

        u = projected[:, j]
        p = pressure[:, j]
        divergence = float(max(abs(d @ u) / area))
        if not np.isfinite(divergence) or divergence > 1e-8:
            raise ValueError("Direct solve did not remove divergence")
        row = dict(
            n=n,
            kx=harmonics[j],
            ky=ky,
            method=method,
            sample="initial" if (harmonics[j], ky) in INITIAL else "holdout",
            acceleration_rms_m_s2=norm(u),
            raw_gradient_rms_m_s2=norm(force - g @ ideal),
            pressure_rms_pa=math.sqrt(area @ abs(p - ideal) ** 2 * n / 4),
            divergence_max_s2=divergence,
        )
        for name, a in (("raw", force - g @ ideal), ("projected", u)):
            for k, label in enumerate(("mean", "variation")):
                row[name + "_" + label + "_rms_m_s2"] = (
                    math.sqrt(
                        sum(abs((a[s][0] + (-1) ** k * a[s][1]) / 2) ** 2 for s in ends)
                        / 4
                    )
                    if ends
                    else ""
                )
        yield row


def main():
    writer = None
    for n in (16, 24, 32, 48, 64, 96, 128):
        for ky in sorted({y for _, y in WAVES}):
            modes = [x for x, y in WAVES if y == ky]
            for method in METHODS:
                for row in measure(n, ky, method, modes):
                    if writer is None:
                        writer = csv.DictWriter(
                            sys.stdout, list(row), lineterminator="\n"
                        )
                        writer.writeheader()
                    writer.writerow(row)


if __name__ == "__main__":
    main()
