"""Polynomial work, flux, surface loads and constraints on a graded wet mesh."""

import unittest

try:
    import numpy as np
    from scipy.sparse import isspmatrix_csr

    from prism_fem import Model
except ModuleNotFoundError as error:
    if error.name not in ("numpy", "scipy"):
        raise
    Model = None


def _integral(power, lo, hi):
    return (hi ** (power + 1) - lo ** (power + 1)) / (power + 1)


def _moment(i, j):
    """Integral of x^i y^j using only the outer and inner rectangles."""
    outer = _integral(i, 0, 2) * _integral(j, 0, 0.5)
    solid = _integral(i, 0.625, 0.875) * _integral(j, 0.375, 0.5)
    return outer - solid


@unittest.skipIf(Model is None, "requires NumPy and SciPy")
class PrismTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.x = [0, 0.35, 0.62, 0.625, 0.705, 0.875, 0.89, 1.37, 2]
        cls.y = [0, 0.28, 0.37, 0.375, 0.395, 0.5]
        cls.mu = 0.73
        cls.fem = Model(cls.x, cls.y, cls.mu)
        x, y = cls.fem.velocity_xy.T
        cls.velocity = np.r_[x**2 * y**2, x**2 * y]

    def test_half_domain_has_only_wet_nodes_and_constrains_correct_components(self):
        f = self.fem
        for coords in (f.velocity_xy, f.pressure_xy):
            x, y = coords.T
            self.assertFalse(np.any((0.625 < x) & (x < 0.875) & (0.375 < y)))
            self.assertEqual(len(set(map(tuple, coords))), len(coords))
        x, y = f.velocity_xy.T
        m = len(x)
        for op in (f.mass, f.stiffness, f.divergence):
            self.assertTrue(isspmatrix_csr(op))
        self.assertEqual(f.mass.shape, (m, m))
        self.assertEqual(f.stiffness.shape, (2 * m, 2 * m))
        self.assertEqual(f.divergence.shape, (len(f.pressure_xy), 2 * m))
        self.assertEqual(len(f.constrained), len(np.unique(f.constrained)))
        solid = ((x == 0.625) | (x == 0.875)) & (y >= 0.375)
        solid |= (y == 0.375) & (0.625 <= x) & (x <= 0.875)
        np.testing.assert_array_equal(f.solid, np.flatnonzero(solid))
        np.testing.assert_array_equal(f.inlet, np.flatnonzero(x == 0))
        np.testing.assert_array_equal(
            np.isin(np.arange(2 * m), f.constrained),
            np.r_[solid | (x == 0), solid | (y == 0) | (y == 0.5)],
        )

    def test_polynomial_mass_divergence_and_symmetric_strain_work(self):
        f = self.fem
        x, y = f.pressure_xy.T
        u = self.velocity[: len(f.velocity_xy)]
        self.assertAlmostEqual(f.mass.sum(), _moment(0, 0), places=14)
        self.assertAlmostEqual(u @ (f.mass @ u), _moment(4, 4), places=14)
        self.assertAlmostEqual(
            (x * y) @ (f.divergence @ self.velocity),
            2 * _moment(2, 3) + _moment(3, 1),
            places=14,
        )
        # 2 u_x² + 2 v_y² + (u_y + v_x)² for u=x²y², v=x²y.
        strain = (
            8 * _moment(2, 4)
            + 2 * _moment(4, 0)
            + 4 * _moment(4, 2)
            + 8 * _moment(3, 2)
            + 4 * _moment(2, 2)
        )
        self.assertAlmostEqual(
            self.velocity @ (f.stiffness @ self.velocity), self.mu * strain, delta=2e-12
        )

    def test_rigid_rotation_has_zero_strain_and_zero_viscous_traction(self):
        f = self.fem
        x, y = f.velocity_xy.T
        rigid = np.r_[1 - y, x]
        np.testing.assert_allclose(f.stiffness @ rigid, 0, atol=3e-13)
        np.testing.assert_allclose(f.divergence @ rigid, 0, atol=1e-14)
        self.assertAlmostEqual(
            f.surface(rigid, np.ones(len(f.pressure_xy)))[1], 0, delta=5e-14
        )

    def test_convection_integrates_degree_six_transverse_terms(self):
        x, y = self.fem.velocity_xy.T
        u, v = np.split(self.fem.convection(self.velocity), 2)
        test = x**2 * y**2
        self.assertAlmostEqual(
            test @ u, 2 * _moment(5, 6) + 2 * _moment(6, 4), places=14
        )
        self.assertAlmostEqual(test @ v, 2 * _moment(5, 5) + _moment(6, 3), places=14)

    def test_half_loads_use_wet_gradient_outward_solid_normal_and_unit_span(self):
        f = self.fem
        x, y = f.pressure_xy.T
        p, shear = f.surface(self.velocity, 5 - x * y)
        self.assertAlmostEqual(p, 0.25 * _integral(1, 0.375, 0.5), places=14)
        stress = (
            -2
            * self.mu
            * 0.375
            * (_integral(2, 0.625, 0.875) + _integral(1, 0.625, 0.875))
        )
        self.assertAlmostEqual(shear, stress, places=14)
        self.assertAlmostEqual(
            f.outlet_flux(self.velocity), 4 * _integral(2, 0, 0.5), places=14
        )

    def test_shifted_obstacle_changes_moment_keeps_area_and_pressure_drop(self):
        f = Model([0, 0.75, 0.9, 1, 2], self.y, shift_x=0.125)
        x, y = f.velocity_xy.T
        self.assertAlmostEqual(f.mass.sum(), _moment(0, 0), places=14)
        self.assertAlmostEqual(
            (f.mass @ x).sum(), _moment(1, 0) - 0.125**2 * 0.25, places=14
        )
        p, shear = f.surface(np.r_[0.375 - y, 0 * y], -f.pressure_xy[:, 0])
        self.assertAlmostEqual(p, 0.25 * 0.125, places=14)
        self.assertAlmostEqual(shear, 0.01 * 0.25, places=14)

    def test_empty_plug_has_zero_convection_and_no_solid_forces(self):
        f = Model([0, 0.3, 1.65, 2], [0, 0.1, 0.5], obstacle=False)
        x = f.velocity_xy[:, 0]
        vel = np.r_[x * 0 + 0.34, x * 0]
        self.assertEqual(len(f.solid), 0)
        np.testing.assert_array_equal(f.convection(vel), 0)
        self.assertEqual(f.surface(vel, 2 - f.pressure_xy[:, 0]), (0, 0))
        self.assertAlmostEqual(f.outlet_flux(vel), 0.17, places=14)

    def test_reject_unfitted_or_singular_geometry_and_negative_viscosity(self):
        with self.assertRaisesRegex(ValueError, "interior prism planes"):
            Model(self.x, self.y, shift_x=0.001)
        with self.assertRaisesRegex(ValueError, "strictly increasing"):
            Model(self.x, [0, 0.375, 0.375, 0.5])
        with self.assertRaisesRegex(ValueError, "distinct Q2"):
            Model([0, 0.625, np.nextafter(0.625, 1), 0.875, 2], self.y)
        with self.assertRaisesRegex(ValueError, "dynamic viscosity"):
            Model(self.x, self.y, mu=-0.1)


if __name__ == "__main__":
    unittest.main()
