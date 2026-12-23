"""Independent properties of the reduced transport matrix."""

import unittest

import numpy as np

import periodic_shear_modes as shear


class PeriodicShearTests(unittest.TestCase):
    def test_mass_inner_product_and_direction(self):
        for n in (16, 32, 64):
            root = np.sqrt(shear.line(n))
            for name in shear.METHODS:
                a = shear.generator(n, name)
                np.testing.assert_allclose(a @ root, 0., atol=1e-15)
                np.testing.assert_allclose(root @ a, 0., atol=1e-15)
                np.testing.assert_allclose(a, -a[::-1, ::-1], atol=1e-15)
                if name != "affine":
                    np.testing.assert_allclose(a.T, -a, atol=1e-15)

    def test_linear_exactness_away_from_periodic_wrap(self):
        width = shear.line(32)
        x = np.cumsum(width)-width/2
        for method, padding in (("affine", 1), ("cycle", 2)):
            a = shear.generator(32, method)
            rate = (a @ (np.sqrt(width)*x)) / np.sqrt(width)
            np.testing.assert_allclose(rate[padding:-padding], -1., atol=1e-14, rtol=0)

    def test_wave_extrema_bound_independently_integrated_phases(self):
        n = 32
        dx = shear.line(n)/n
        hi = np.cumsum(dx)
        k = 2*np.pi
        for method in shear.METHODS:
            transit = np.linalg.matrix_power(shear.advance(shear.generator(n, method), .4), 80)
            low, high = shear.smooth_errors(n, transit)
            phases = np.linspace(0, np.pi, 1001)
            sine = np.cos(k*(hi - dx)[:, None] + phases) - np.cos(k*hi[:, None] + phases)
            initial = sine / (k*np.sqrt(dx)[:, None])
            errors = np.linalg.norm(transit @ initial - initial, axis=0)
            self.assertAlmostEqual(errors.min(), low, delta=1e-6)
            self.assertAlmostEqual(errors.max(), high, delta=1e-6)

    def test_inflow_pulse_and_maximum_gain(self):
        for name in shear.METHODS:
            a = shear.generator(16, name)
            for sign in (1, -1):
                step = shear.advance(a, sign*.125)
                initial = np.zeros(len(a))
                initial[1 if sign == 1 else -2] = 1.
                # Density 2 kg/m³, speed 1 m/s, one coarse cell in a
                # unit cross section, matching the solver pulse test.
                change = (np.linalg.norm(step @ initial)**2-1)/8
                if name == "affine":
                    self.assertAlmostEqual(change, .00252022700712, places=13)
                    self.assertGreater(np.linalg.norm(step, 2), 1.01)
                else:
                    self.assertLess(change, 0.)
                    self.assertAlmostEqual(np.linalg.norm(step, 2), 1., places=13)


if __name__ == "__main__":
    unittest.main()
