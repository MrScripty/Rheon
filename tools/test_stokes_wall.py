"""Check the slab control against analytic profiles and the 3D target."""

from itertools import product
import math
import unittest

import stokes_wall as wall


class WallTest(unittest.TestCase):
    def test_exact_parabolic_slab_averages(self):
        # Average of x(1-x) between consecutive sample planes.
        for n in (4, 7, 32):
            u = [(i + 0.5) / n - (i * i + i + 1 / 3) / n**2 for i in range(n)]
            delta, left, right = wall.diffusion(u, True)
            self.assertAlmostEqual(n * left, 1)
            self.assertAlmostEqual(n * right, -1)
            for v in delta:
                self.assertAlmostEqual(n**2 * v, -2)
            baseline, _, _ = wall.diffusion(u, False)
            self.assertAlmostEqual(n**2 * baseline[0], -4 / 3)

    def test_momentum_and_viscous_work_on_asymmetric_states(self):
        for u in product((-2, 0, 1), repeat=5):
            for quadratic in (False, True):
                delta, left, right = wall.diffusion(u, quadratic)
                self.assertEqual(sum(delta), right - left)
                loss = -sum(x * y for x, y in zip(u, delta, strict=True))
                self.assertEqual(loss, wall.strain_loss(u, quadratic))
                self.assertGreaterEqual(loss, 0.0)
                self.assertLessEqual(sum(x * x for x in delta), 6 * loss)

    def test_matches_independent_3d_aperture_and_nested_averages(self):
        coarse, d_coarse, _ = wall.target(64)
        fine, d_fine, high = wall.target(128)
        self.assertAlmostEqual(
            fine[-1] * math.sin(7 * math.pi / 8), 0.00120732211803305776, delta=1e-15
        )
        for x, y in ((coarse, fine), (d_coarse, d_fine)):
            for i, v in enumerate(x):
                self.assertAlmostEqual(v, 0.5 * (y[2 * i] + y[2 * i + 1]), delta=1e-13)

        # At x=1 only the second derivative of the X factor survives.
        # Integrate the degree-eight Z factor with five-point Gauss quadrature.
        def factor(t, planes):
            return math.prod((t - p) ** 2 for p in planes)

        nodes = (
            0,
            -0.5384693101056831,
            0.5384693101056831,
            -0.906179845938664,
            0.906179845938664,
        )
        weights = (
            0.5688888888888889,
            0.4786286704993665,
            0.4786286704993665,
            0.2369268850561891,
            0.2369268850561891,
        )
        z_mean = sum(
            w * factor((65.5 + 0.5 * t) / 128, [0, 0.28, 0.72, 1]) / 2
            for t, w in zip(nodes, weights, strict=True)
        )
        planes = [0, 0.21, 0.42, 0.79]
        expected = -6e10 * factor(1, planes) * factor(118 / 128, [*planes, 1]) * z_mean
        self.assertAlmostEqual(high, expected, delta=1e-14)

    def test_reversal_is_stable_and_accurate_for_both_steps(self):
        for steps in (16, 128):
            base = wall.run(128, steps, False)
            improved = wall.run(128, steps, True)
            for k in ("speed_max_m_s", "high_wall_max_pa"):
                self.assertGreater(improved[k], 0.0)
                self.assertLess(improved[k], 0.4 * base[k])
        for n, count in [(3, 4), (8, 0), (512, 4)]:
            with self.assertRaises(ValueError):
                wall.run(n, count, True)


if __name__ == "__main__":
    unittest.main()
