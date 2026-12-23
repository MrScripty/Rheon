"""Integrate independent velocity point samples on overlapping physical cells."""

from itertools import product
import unittest

try:
    import numpy as np
    from bracket_inertia_moments import Moments
except ModuleNotFoundError as error:
    if error.name not in ("numpy", "scipy"):
        raise
    Moments = None


# Mean, component-linear RT0 term, and the two linear and one bilinear
# transverse terms of a differentiated Q1 basis.
MODES = (
    ((0, 0, 0), (1, 0, 0), (0, 1, 0), (0, 0, 1), (0, 1, 1)),
    ((0, 0, 0), (0, 1, 0), (1, 0, 0), (0, 0, 1), (1, 0, 1)),
    ((0, 0, 0), (0, 0, 1), (1, 0, 0), (0, 1, 0), (1, 1, 0)),
)


def _cells(grid):
    cells = np.array(list(product(*(range(len(axis) - 1) for axis in grid)))).T
    low = np.array([axis[i] for axis, i in zip(grid, cells)])
    high = np.array([axis[i + 1] for axis, i in zip(grid, cells)])
    return cells, low, high


def _sample_potential(fields, cell, t, h):
    # Evaluate pressure on [0,1]^3, then use a complex step in metres.
    base, extra, scale = fields

    def pressure(s):
        basis = (np.ones_like(s), 2 * s - 1, 6 * s**2 - 6 * s + 1)

        def value(modes):
            return sum(
                c[cell][:, None] * basis[i][0] * basis[j][1] * basis[k][2]
                for (i, j, k), c in modes.items()
            )

        return value(base) + scale * value(extra)

    velocity = []
    for d in range(3):
        shifted = t.astype(complex)
        shifted[d] += 1e-20j / h[d]
        velocity.append(-pressure(shifted).imag / 1e-20)
    return velocity


def _sample_flux(fields, cell, t):
    normal, slopes, bubble, scale = fields
    velocity = []
    for d in range(3):
        value = scale * bubble[d][cell][:, None] * 6 * t[d] * (t[d] - 1)
        for side, fraction in enumerate((1 - t[d], t[d])):
            face = list(cell)
            face[d] = face[d] + side
            index = tuple(face)
            trace = normal[d][index][:, None] + scale * sum(
                slopes[d, k][index][:, None] * (2 * t[k] - 1)
                for k in range(3)
                if k != d
            )
            value += fraction * trace
        velocity.append(value)
    return velocity


def _quadrature(dual, inlet, potential, flux):
    # Enumerate every box pair instead of assuming a shared mesh or a
    # particular ratio of cell widths. Three points per axis integrate
    # products through degree five, including P2 on one grid times P1 on another.
    cells, a, b = _cells(inlet)
    target, c, d = _cells(dual)
    low = np.maximum(a[:, :, None], c[:, None, :])
    high = np.minimum(b[:, :, None], d[:, None, :])
    i, j = np.nonzero(np.all(low < high, axis=0))
    width = (high - low)[:, i, j, None]
    u, w = np.polynomial.legendre.leggauss(3)
    points = np.array(list(product((u + 1) / 2, repeat=3))).T
    weights = np.prod(list(product(w / 2, repeat=3)), axis=1)
    x = low[:, i, j, None] + width * points[:, None, :]
    h = (b - a)[:, i, None]
    t = (x - a[:, i, None]) / h
    local = 2 * (x - c[:, j, None]) / (d - c)[:, j, None] - 1
    cell = tuple(cells[:, i])
    p = _sample_potential(potential, cell, t, h)
    q = _sample_flux(flux, cell, t)
    shape = tuple(len(axis) - 1 for axis in dual)
    for axis, modes in enumerate(MODES):
        for mode in modes:
            test = np.prod(local ** np.array(mode)[:, None, None], axis=0)
            pair = []
            for field in (p, q):
                values = np.zeros(shape)
                terms = np.prod(width, axis=0) * test * field[axis]
                np.add.at(values, tuple(target[:, j]), terms @ weights)
                pair.append(values)
            yield axis, mode, pair


@unittest.skipIf(Moments is None, "Moment transfer needs NumPy and SciPy")
class MomentTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.inlet = (
            np.array([0, 0.11, 0.29, 0.53, 0.72, 1]),
            np.array([0, 0.16, 0.41, 0.69, 1]),
            np.array([0, 0.08, 0.32, 0.5]),
        )
        cls.dual = (
            np.array([0, 0.29, 0.61, 1]),
            np.array([0, 0.35, 1]),
            np.array([0, 0.04, 0.17, 0.32, 0.5]),
        )
        cls.shape = tuple(len(axis) - 1 for axis in cls.inlet)
        cls.faces = [
            tuple(n + (i == d) for i, n in enumerate(cls.shape)) for d in range(3)
        ]

    def test_offset_coarse_and_fine_cells_match_direct_overlap_quadrature(self):
        # Cellwise coefficients deliberately vary across every axis so
        # that aliasing or swapping transverse modes changes the integral.
        rng = np.random.default_rng(5107)
        base = {m: rng.standard_normal(self.shape) for m in product(range(2), repeat=3)}
        extra = {
            m: rng.standard_normal(self.shape)
            for m in product(range(3), repeat=3)
            if m.count(2) <= 1
        }
        potential = (base, extra, -0.63)
        normal = [rng.standard_normal(s) for s in self.faces]
        slopes = {
            (d, k): rng.standard_normal(self.faces[d])
            for d, k in product(range(3), repeat=2)
            if d != k
        }
        bubble = [rng.standard_normal(self.shape) for _ in range(3)]
        flux = (normal, slopes, bubble, 1.17)
        p = Moments(self.dual, self.inlet)
        q = Moments(self.dual, self.inlet)
        p.potential(*potential)
        q.flux(*flux)
        expected = list(_quadrature(self.dual, self.inlet, potential, flux))
        for axis, modes in enumerate(MODES):
            self.assertEqual(set(p.values[axis]), set(modes))
            self.assertEqual(set(q.values[axis]), set(modes))
        for axis, mode, pair in expected:
            with self.subTest(axis=axis, mode=mode):
                for trial, integral in zip((p, q), pair):
                    self.assertGreater(np.max(np.abs(integral)), 1e-6)
                    np.testing.assert_allclose(
                        trial.values[axis][mode], integral / 2, rtol=0, atol=8e-16
                    )
        p.flux(*flux)
        for axis, mode, (u, v) in expected:
            np.testing.assert_allclose(
                p.values[axis][mode], (u + v) / 2, rtol=0, atol=8e-16
            )

    def test_constant_velocity_and_affine_pressure_sign_and_half_domain_volume(self):
        velocity = (1.25, -0.75, 2.5)
        slopes = {
            (d, k): np.zeros(self.faces[d])
            for d, k in product(range(3), repeat=2)
            if d != k
        }
        bubble = [np.zeros(self.shape) for _ in velocity]
        volume = np.prod(np.meshgrid(*map(np.diff, self.dual), indexing="ij"), axis=0)
        centers = np.ix_(*((axis[1:] + axis[:-1]) / 2 for axis in self.inlet))
        dot_product = sum(v * x for v, x in zip(velocity, centers))
        self.assertAlmostEqual(float(volume.sum()), 0.5)
        for sign in (-1, 1):
            moments = Moments(self.dual, self.inlet)
            normal = [np.full(shape, v) for shape, v in zip(self.faces, velocity)]
            moments.flux(normal, slopes, bubble, 1.0)
            # p = sign * velocity dot position.
            base = {(0, 0, 0): sign * dot_product}
            for d, h in enumerate(np.ix_(*map(np.diff, self.inlet))):
                mode = tuple(int(d == i) for i in range(3))
                base[mode] = np.broadcast_to(sign * velocity[d] * h / 2, self.shape)
            moments.potential(base, {}, 0.0)
            for d, fields in enumerate(moments.values):
                for mode, values in fields.items():
                    expected = velocity[d] * volume if sign < 0 and not any(mode) else 0
                    np.testing.assert_allclose(values, expected, rtol=0, atol=2e-16)

    def test_shared_solid_planes_do_not_spread_cell_data_into_fluid(self):
        # Both grids fit the box x < .29, z >= .32 even though their
        # interiors differ. Excite only the dry side of both planes.
        solid = np.zeros(self.shape)
        solid[:2, :, 2:] = 1
        moments = Moments(self.dual, self.inlet)
        moments.potential({(1, 1, 1): solid}, {}, 0.0)
        moments.flux([np.zeros(s) for s in self.faces], {}, [solid] * 3, 0.9)
        dry = np.zeros(tuple(len(e) - 1 for e in self.dual), dtype=bool)
        dry[0, :, -1] = True
        for fields in moments.values:
            self.assertTrue(np.any(fields[(0, 0, 0)][dry]))
            for values in fields.values():
                np.testing.assert_array_equal(values[~dry], 0.0)


if __name__ == "__main__":
    unittest.main()
