"""Evaluate enriched trial polynomials at points, independently of modal energies."""

from itertools import product
import unittest

try:
    import numpy as np
    from scipy.sparse.linalg import spsolve

    import bracket_inertia_recovery as recovery
    from bracket_inertia_flux import flux
    from bracket_inertia_potential import potential
except ModuleNotFoundError as error:
    if error.name not in ("numpy", "scipy"):
        raise
    recovery = None


def quadrature():
    """Three-point Gauss averages, exact through degree five on each axis."""
    x, w = np.polynomial.legendre.leggauss(3)
    points = np.array(list(product(x, repeat=3))).T
    weights = np.array(list(product(w / 2, repeat=3))).prod(axis=1)
    return points, weights


def pressure(modes, t, scale):
    # Local coordinates t are in [-1,1]. The last index runs over points.
    basis = (np.ones_like(t), t, 0.5 * (3 * t**2 - 1))

    def evaluate(field):
        return sum(
            c[..., None] * basis[i][0] * basis[j][1] * basis[k][2]
            for (i, j, k), c in field.items()
        )

    return evaluate(modes[0]) + scale * evaluate(modes[1])


def velocity(modes, t, scale):
    normal, slopes, bubble = modes
    components = []
    for d in range(3):
        face = normal[d][..., None] + scale * sum(
            slopes[d, k][..., None] * t[k] for k in range(3) if k != d
        )
        left = face.take(range(face.shape[d] - 1), axis=d)
        right = face.take(range(1, face.shape[d]), axis=d)
        linear = ((1 - t[d]) * left + (1 + t[d]) * right) / 2
        components.append(linear + scale * bubble[d][..., None] * 1.5 * (t[d] ** 2 - 1))
    return np.stack(components, axis=-1)


def differentiate(field, t, d, h):
    # Complex-step differentiation of sampled polynomials in physical units.
    offset = t.astype(complex)
    offset[d] += 1e-20j
    return field(offset).imag * (2e20 / h[..., None])


def extremum(function):
    """Fit the measured quadratic over an unclipped trial direction."""
    left, centre, right = (function(s) for s in (-1, 0, 1))
    return (left - right) / (2 * (left + right - 2 * centre))


@unittest.skipIf(recovery is None, "The fitted trial fields need NumPy and SciPy")
class RecoveryTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.edges = (
            np.array([0, 0.12, 0.33, 0.51, 0.82, 1]),
            np.array([0, 0.2, 0.45, 0.68, 1]),
            np.array([0, 0.11, 0.29, 0.5]),
        )
        # A stepped notch exposes solid faces in every direction, including
        # an overhang and edges shared by different numbers of wet cells.
        wet = cls.wet = np.ones((5, 4, 3), dtype=bool)
        wet[1:3, 1, 1:] = False
        wet[1, 2, 1] = False
        widths = cls.widths = tuple(map(np.diff, cls.edges))
        cls.h = np.ix_(*widths)
        cls.volume = cls.h[0] * cls.h[1] * cls.h[2]
        cls.t, cls.w = quadrature()
        fields = []
        cls.basic_p = potential(cls.edges, wet, spsolve, observer=fields.append)
        cls.basic_q = flux(cls.edges, wet, spsolve, observer=fields.append)
        cls.values, cls.faces = fields
        cls.p = recovery._potential_modes(cls.values, wet, widths)
        cls.q = recovery._flux_modes(widths, wet, cls.faces)

    def test_shared_traces_solid_walls_and_face_means(self):
        # On a face, three distinct coordinates per tangent determine the
        # entire polynomial. Repeated normal samples integrate to unit weight.
        for d in range(3):

            def trace(side):
                t = self.t.copy()
                t[d] = side
                return pressure(self.p, t, 1), velocity(self.q, t, 1)[..., d]

            p0, u0 = trace(-1)
            p1, u1 = trace(1)
            if d == 0:
                np.testing.assert_allclose(p1[-1], 0, atol=1e-14)
                np.testing.assert_allclose(u0[0], 1, atol=1e-14, rtol=0)
                self.assertGreater(np.max(np.ptp(u1[-1], axis=-1)), 1e-5)
            for cell in zip(*np.where(self.wet)):
                area = self.volume[cell] / self.widths[d][cell[d]]
                for side, u in enumerate((u0, u1)):
                    face = list(cell)
                    face[d] += side
                    mean = self.faces[d][tuple(face)] / area
                    self.assertAlmostEqual(u[cell] @ self.w, mean, delta=2e-14)
                    other = list(cell)
                    other[d] += 2 * side - 1
                    other = tuple(other)
                    if not 0 <= other[d] < self.wet.shape[d]:
                        if d == 0:
                            continue
                    elif self.wet[other]:
                        if side:
                            for left, right in ((p1, p0), (u1, u0)):
                                np.testing.assert_allclose(
                                    left[cell], right[other], atol=1e-14, rtol=0
                                )
                        continue
                    np.testing.assert_allclose(u[cell], 0, atol=1e-14)

    def test_bubbles_preserve_pointwise_divergence_even_for_imbalanced_data(self):
        perturbed = [f.copy() for f in self.faces]
        perturbed[2][3, 1, 1] += 0.018
        for faces in (self.faces, perturbed):
            modes = recovery._flux_modes(self.widths, self.wet, faces)
            reference = sum(np.diff(q, axis=d) for d, q in enumerate(faces))
            reference /= self.volume
            for d in range(3):
                self.assertGreater(np.max(abs(modes[2][d][self.wet])), 1e-3)
            div = sum(
                differentiate(
                    lambda t: velocity(modes, t, 1)[..., d], self.t, d, self.h[d]
                )
                for d in range(3)
            )
            error = div - reference[..., None]
            self.assertLess(np.max(abs(error[self.wet])), 4e-14)

    def test_recovered_bounds_and_gap_by_quadrature(self):
        weights = (self.volume * self.wet)[..., None] * self.w
        inlet = self.t.copy()
        inlet[0] = -1
        area = self.h[1][0] * self.h[2][0]
        baseline = self.edges[2][-1]

        def gradient(scale):
            return np.stack(
                [
                    differentiate(lambda t: pressure(self.p, t, scale), self.t, d, h)
                    for d, h in enumerate(self.h)
                ],
                axis=-1,
            )

        def square(field):
            return np.sum(weights * (field**2).sum(axis=-1))

        def lower(scale):
            trace = pressure(self.p, inlet, scale)[0] @ self.w
            return 2 * np.sum(area * trace) - square(gradient(scale)) - baseline

        def upper(scale):
            return square(velocity(self.q, self.t, scale)) - baseline

        a, b = extremum(lower), extremum(upper)
        self.assertLess(max(abs(a), abs(b)), 2)
        low = recovery.recover_potential(self.edges, self.wet, self.values)["lower_m3"]
        high = recovery.recover_flux(self.edges, self.wet, self.faces)["upper_m3"]
        self.assertAlmostEqual(lower(0), self.basic_p["lower_m3"], delta=2e-14)
        self.assertAlmostEqual(upper(0), self.basic_q["upper_m3"], delta=2e-14)
        self.assertGreater(low, lower(0) + 1e-6)
        self.assertLess(high, upper(0) - 1e-6)
        self.assertAlmostEqual(low, lower(a), delta=2e-14)
        self.assertAlmostEqual(high, upper(b), delta=2e-14)
        gap = square(velocity(self.q, self.t, b) + gradient(a))
        self.assertAlmostEqual(high - low, gap, delta=2e-14)

    def test_nonzero_outlet_is_rejected(self):
        bad = self.values.copy()
        bad[-1, 1, 2] = 1e-12
        with self.assertRaisesRegex(ValueError, "^Nonzero outlet trace$"):
            recovery.recover_potential(self.edges, self.wet, bad)

    def test_full_correction_reproduces_quadratic_edges_on_unequal_intervals(self):
        def exact(x, y, z):
            return (1 - x) * (1 + 0.25 * x + 0.8 * y**2 - 0.4 * z**2 + y * z)

        values = exact(*np.ix_(*self.edges))
        modes = recovery._potential_modes(values, np.ones_like(self.wet), self.widths)
        origins = np.ix_(*(axis[:-1] for axis in self.edges))
        xyz = [
            lo[..., None] + h[..., None] * (1 + point) / 2
            for lo, h, point in zip(origins, self.h, self.t)
        ]
        np.testing.assert_allclose(
            pressure(modes, self.t, 1), exact(*xyz), atol=2e-15, rtol=0
        )

    def test_exact_affine_duct_has_no_excess(self):
        edges = tuple(np.array([0.0, 0.25, 1.0]) for _ in range(3))
        wet = np.ones((2, 2, 2), dtype=bool)
        values = np.broadcast_to(1 - edges[0][:, None, None], (3, 3, 3))
        faces = [np.zeros(np.array(wet.shape) + e) for e in np.eye(3, dtype=int)]
        faces[0][:] = np.outer(np.diff(edges[1]), np.diff(edges[2]))
        self.assertEqual(recovery.recover_flux(edges, wet, faces)["upper_m3"], 0.0)
        self.assertEqual(
            recovery.recover_potential(edges, wet, values)["lower_m3"], 0.0
        )
