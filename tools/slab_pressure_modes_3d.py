"""Direct pressure projection on a 3D periodic slab with a 2:1 change in spacing.

    OPENBLAS_NUM_THREADS=1 python3 -B tools/slab_pressure_modes_3d.py > modes3d.csv

One transverse tile of size H by H represents a whole Fourier component.
The four fine unknowns are ordered with Y varying first. Pressure is in Pa
and the source is its gradient divided by density 1 kg/m³. A perfect
projection would leave zero acceleration. No time integration or walls.
"""

import csv
from dataclasses import dataclass
import math
from operator import index
import sys

import numpy as np

import slab_pressure_modes as planar


METHODS = ("uniform", "coarse", "cycle", "span", "slope", "matched")
SIZES = (16, 24, 32, 48, 64, 96, 128)
PLANAR = tuple((x, y, 0) for x, y in planar.WAVES)
ROTATED = tuple((x, 0, y) for x, y in planar.WAVES)
NORMAL = ((1, 0, 0), (3, 0, 0))
OBLIQUE = (
    (1, 1, 1),
    (2, 1, 1),
    (0, 1, 2),
    (0, 2, 1),
    (1, 1, 2),
    (1, 2, 1),
    (2, -1, 3),
    (2, 3, -1),
    (3, 2, 3),
    (3, 3, 2),
    (0, 3, 3),
    (3, 3, 3),
)
WAVES = PLANAR + ROTATED + NORMAL + OBLIQUE
STRIPES = np.array([[-1, 1, -1, 1], [-1, -1, 1, 1]])


@dataclass(frozen=True)
class Layer:
    width: float
    cells: slice
    left: slice
    y: slice
    z: slice


def layers(n, method):
    """Group a 2D strip's one or two samples per layer into squares."""
    if method not in METHODS:
        raise ValueError("Unknown 3D pressure method")
    widths = [strip.width for strip in planar.layers(n, method)]
    counts = [1 if w == 2 / n else 4 for w in widths]
    edges = [max(c, counts[i - 1]) for i, c in enumerate(counts)]
    y, z = sum(edges), sum(edges) + sum(counts)
    grid = []
    cell = face = 0
    for w, c, f in zip(widths, counts, edges, strict=True):
        grid.append(
            Layer(
                w,
                slice(cell, cell + c),
                slice(face, face + f),
                slice(y + cell, y + cell + c),
                slice(z + cell, z + cell + c),
            )
        )
        cell += c
        face += f
    return grid


def chain_mass(diagonal, weight):
    """Mass reduced by weight times the sum of successive squared differences."""
    difference = np.diff(np.eye(len(diagonal)), axis=0)
    matrix = np.diag(diagonal) - weight * (difference.T @ difference)
    np.linalg.cholesky(matrix)
    return matrix


class Slab:
    def __init__(self, n, ky, kz, method):
        n, ky, kz = index(n), index(ky), index(kz)
        self.grid = layers(n, method)
        if max(abs(ky), abs(kz)) >= n // 4:
            raise ValueError("Use transverse harmonics below coarse Nyquist")
        self.n, self.method = n, method
        self.h, self.big = 1 / n, 2 / n
        self.transverse = (ky, kz)
        self.phase = np.exp(2j * np.pi * self.big * np.array(self.transverse))
        self.cells, self.faces = self.grid[-1].cells.stop, self.grid[-1].z.stop
        self.div = np.zeros((self.cells, self.faces), complex)
        self.mass = np.empty(self.faces)
        self.volume = np.empty(self.cells)
        self.ends = []
        self.returns = []
        self._assemble()

    def _assemble(self):
        for i, layer in enumerate(self.grid):
            previous = self.grid[i - 1]
            x = layer.left
            count = x.stop - x.start
            area = self.big**2 / count
            self.mass[x] = area * (previous.width + layer.width) / 2
            self.volume[layer.cells] = layer.width**3
            # One outward integrated flux per geometric face. A coarse
            # cell abutting a split face receives all four contributions.
            for side, sign in ((previous, 1), (layer, -1)):
                m = side.cells.stop - side.cells.start
                self.div[side.cells, x] = (
                    sign * area * np.eye(m).repeat(count // m, axis=1)
                )
            if previous.width != layer.width:
                coarse, sign = (
                    (previous, -1) if previous.width == self.big else (layer, 1)
                )
                self.ends.append(x)
                for t, face in enumerate((coarse.y, coarse.z)):
                    # Subtract the mean around each periodic row. A zero
                    # frequency in that direction removes the whole stripe,
                    # including when the other transverse mode is nonzero.
                    if self.transverse[t]:
                        row = sign * (1 + self.phase[t]) * STRIPES[t] / 32
                        self.returns.append((face.start, x, row))
            for t, faces in enumerate((layer.y, layer.z)):
                self.mass[faces] = layer.width**3
                for j, f in enumerate(range(faces.start, faces.stop)):
                    # Fine rows have two sites along each axis. Only
                    # links crossing the tile boundary pick up a phase.
                    coarse = layer.width == self.big
                    other = j if coarse else j ^ (1 << t)
                    wrap = coarse or other < j
                    factor = self.phase[t].conjugate() if wrap else 1
                    self.div[layer.cells.start + j, f] += layer.width**2
                    self.div[layer.cells.start + other, f] -= layer.width**2 * factor

    def inverse_mass(self, rhs):
        """Apply the paired inverse to a face impulse vector or columns."""
        if rhs.ndim == 1:
            return self.inverse_mass(rhs[:, None])[:, 0]
        if rhs.ndim != 2 or rhs.shape[0] != self.faces:
            raise ValueError("Expected one impulse per face in each column")
        result = rhs / self.mass[:, None]
        if self.method == "cycle":
            # The fine half alone carries deviations, one third of
            # the full mass. The normal mean keeps the full span.
            for face in self.ends:
                result[face] += 2 * (result[face] - result[face].mean(axis=0))
        if self.method != "matched":
            return result
        # Walk from the right interface through x=0 to the left interface.
        # Only the normal means on this chain change. At a split face the
        # mean spans four samples with a combined mass 3H³/4.
        q = self.n // 8
        chain = self.grid[-q:] + self.grid[:q]
        normal = [layer.left for layer in chain] + [self.grid[q].left]
        size = self.big**3
        matrix = chain_mass([self.mass[f].sum() for f in normal], size / 8)
        means = np.linalg.solve(matrix, np.stack([rhs[f].sum(axis=0) for f in normal]))
        for f, mean in zip(normal, means, strict=True):
            result[f] += mean - result[f].mean(axis=0)
        # Each tangential component couples across neighbouring coarse
        # layers and along its own axis, with no coupling across the other.
        for t, name in enumerate(("y", "z")):
            indices = [getattr(layer, name).start for layer in chain]
            diagonal = self.mass[indices] - size * abs(1 - self.phase[t]) ** 2 / 16
            matrix = chain_mass(diagonal, size / 16)
            result[indices] = np.linalg.solve(matrix, rhs[indices])
        return result

    def gradient(self):
        # G = -B M⁻¹ B† D†. B differs from identity on only four rows.
        rhs = -self.div.conj().T
        for t, x, row in self.returns:
            rhs[x] += row.conj()[:, None] * rhs[t]
        gradient = self.inverse_mass(rhs)
        if self.method != "slope":
            for t, x, row in self.returns:
                gradient[t] += row @ gradient[x]
        return gradient

    def exact(self, kx):
        """Cell pressure and gradient face averages of a unit Fourier mode."""
        kx = index(kx)
        if abs(kx) >= self.n // 4 or (kx, *self.transverse) == (0, 0, 0):
            raise ValueError("Expected a nonconstant harmonic below coarse Nyquist")
        ky, kz = self.transverse
        k = np.array([kx, ky, kz])
        wave = 2j * np.pi * k
        p = np.empty(self.cells, complex)
        force = np.empty(self.faces, complex)
        x = 0.0
        for layer in self.grid:
            width = layer.width
            sx, sy, sz = np.sinc(k * width)
            for j, c in enumerate(range(layer.cells.start, layer.cells.stop)):
                y = (j % 2 + 0.5) * width - self.h
                z = (j // 2 + 0.5) * width - self.h
                phase = np.exp(wave @ [x + width / 2, y, z])
                p[c] = phase * sx * sy * sz
                force[layer.y.start + j] = (
                    wave[1] * phase * np.exp(wave[1] * width / 2) * sx * sz
                )
                force[layer.z.start + j] = (
                    wave[2] * phase * np.exp(wave[2] * width / 2) * sx * sy
                )
            w = self.big if layer.left.stop - layer.left.start == 1 else self.h
            factor = wave[0] * np.sinc(ky * w) * np.sinc(kz * w)
            for j, f in enumerate(range(layer.left.start, layer.left.stop)):
                y = (j % 2 + 0.5) * w - self.h
                z = (j // 2 + 0.5) * w - self.h
                force[f] = factor * np.exp(wave @ [x, y, z])
            x += width
        return p, force

    def square(self, value):
        # Real physical field averaged across all transverse translations.
        if any(self.transverse):
            return abs(value) ** 2 / 2
        return value.real**2

    def norm(self, velocity):
        # Measure every method on the stored masses. In the exterior
        # half cell only the normal mean contributes to kinetic energy.
        total = self.mass @ self.square(velocity)
        for face in self.ends:
            u = velocity[face]
            total -= self.h**3 * self.square(u - u.mean()).sum()
        return math.sqrt(total / self.big**2)

    def interface(self, velocity):
        fields = ("mean", "variation", "y_stripe", "z_stripe", "checkerboard")
        if not self.ends:
            return dict.fromkeys(fields, "")
        values = np.stack([velocity[f] for f in self.ends])
        patterns = np.vstack((np.ones(4), STRIPES, STRIPES.prod(axis=0)))
        powers = self.square(values @ patterns.T / 4).mean(axis=0)
        return dict(
            zip(
                fields, np.sqrt([powers[0], powers[1:].sum(), *powers[1:]]), strict=True
            )
        )


def system(n, ky, kz, method):
    slab = Slab(n, ky, kz, method)
    return slab.div, slab.gradient()


def measure(n, ky, kz, method, harmonics):
    """Project all selected X harmonics sharing the same Y and Z frequencies."""
    harmonics = tuple(harmonics)
    slab = Slab(n, ky, kz, method)
    d, g = slab.div, slab.gradient()
    matrix = -d @ g
    if ky == kz == 0:
        # Fix the constant pressure mode by zero volume-weighted mean.
        gauge = slab.volume / np.linalg.norm(slab.volume)
        matrix += slab.h * np.outer(gauge, gauge)
    if method != "slope":
        if np.max(abs(matrix - matrix.conj().T)) > 1e-12:
            raise ValueError("Non-Hermitian paired pressure matrix")
        np.linalg.cholesky(matrix)
    solutions = [slab.exact(kx) for kx in harmonics]
    ideal, force = (np.column_stack(cols) for cols in zip(*solutions, strict=True))
    pressure = np.linalg.solve(matrix, -(d @ force))
    projected = force - g @ pressure
    raw = force - g @ ideal
    for j, kx in enumerate(harmonics):
        divergence = float(np.max(abs(d @ projected[:, j]) / slab.volume))
        if not np.isfinite(divergence) or divergence > 1e-8:
            raise ValueError("Direct solve did not remove divergence")
        if ky and kz:
            sample = "oblique"
        elif ky:
            sample = "planar"
        elif kz:
            sample = "rotated"
        else:
            sample = "normal"
        row = dict(
            n=n,
            kx=kx,
            ky=ky,
            kz=kz,
            method=method,
            sample=sample,
            acceleration_rms_m_s2=slab.norm(projected[:, j]),
            raw_gradient_rms_m_s2=slab.norm(raw[:, j]),
            pressure_rms_pa=math.sqrt(
                slab.volume @ slab.square(pressure[:, j] - ideal[:, j]) / slab.big**2
            ),
            divergence_max_s2=divergence,
        )
        for name, fields in (("raw", raw), ("projected", projected)):
            for field, value in slab.interface(fields[:, j]).items():
                row[f"{name}_{field}_rms_m_s2"] = value
        yield row


def main():
    writer = None
    for n in SIZES:
        for ky, kz in sorted({(y, z) for _, y, z in WAVES}):
            modes = [x for x, y, z in WAVES if (y, z) == (ky, kz)]
            for method in METHODS:
                for row in measure(n, ky, kz, method, modes):
                    if writer is None:
                        writer = csv.DictWriter(
                            sys.stdout, list(row), lineterminator="\n"
                        )
                        writer.writeheader()
                    writer.writerow(row)


if __name__ == "__main__":
    main()
