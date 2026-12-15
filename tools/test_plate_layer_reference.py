"""Depth-resolved checks on the transient smooth-ramp plate solution."""

import math
import unittest

from plate_layer_reference import cumulative_impulse_pa_s, shear_pa
import plate_transition_reference as wall


def direct(t, depth, panels):
    """Composite Simpson in physical release time, at strictly positive depth.

    For the impulse, integrate the response to each speed increment in
    time using its erfc primitive, then add all the increments. This uses
    acceleration even for the impulse and has no contributions from
    releases after the ramp.
    """
    dt = min(t, 0.006) / panels
    shear, impulse = [], []
    for i in range(1, panels):
        released = i * dt
        q = released / 0.006
        acceleration = 0.1 * 6 * q * (1 - q) / 0.006
        weight = (4 if i % 2 else 2) * dt / 3
        age = t - released
        z = depth / math.sqrt(0.004 * age)
        kernel = math.exp(-z * z) / math.sqrt(math.pi)
        increment = acceleration * weight * math.sqrt(0.001 / age)
        shear.append(increment * kernel)
        impulse.append(increment * 2 * age * (kernel - z * math.erfc(z)))
    # Both endpoint contributions vanish at positive depth.
    return math.fsum(shear), math.fsum(impulse)


class LayerTests(unittest.TestCase):
    def test_wall_matches_closed_form_through_ramp_and_hold(self):
        for t in (0, 6e-15, 0.0004, 0.003, 0.006, 0.00601, 0.012, 0.6, 1e6):
            for f, reference in (
                (shear_pa, wall.shear_pa),
                (cumulative_impulse_pa_s, wall.cumulative_impulse_pa_s),
            ):
                with self.subTest(t=t, field=f.__name__):
                    self.assertTrue(math.isclose(f(t, 0), reference(t), rel_tol=2e-14))

    def test_direct_release_time_quadrature(self):
        for t, y in (
            (0.0012, 0.0011),
            (0.005, 0.002),
            (0.006, 0.003),
            (0.0068, 0.0004),
            (0.012, 0.004),
            (0.012, 0.03),
            (0.012, 0.1),
            (0.012, 0.15),
        ):
            count = 16384 if y >= 0.1 else 2048
            coarse, fine = direct(t, y, count), direct(t, y, count * 2)
            for f, a, b in zip(
                (shear_pa, cumulative_impulse_pa_s), coarse, fine, strict=True
            ):
                with self.subTest(t=t, depth=y, field=f.__name__):
                    expected = b + (b - a) / 15
                    self.assertGreater(expected, 0)
                    # Relative tolerance also checks the extremely small
                    # positive stresses outside the resolved fluid layer.
                    self.assertAlmostEqual(f(t, y) / expected, 1, delta=2e-11)

    def test_slab_momentum_from_rest_and_between_intervals(self):
        # Density is 1 kg/m³. Integrate the imposed body acceleration
        # and subtract the momentum actually acquired by the slab.
        for lo, hi in (
            (0, 1e-8),
            (0.0004, 0.0004001),
            (0.001, 0.002),
            (0.002, 0.006),
            (0.002, 0.1),
            (0, 0.1),
        ):
            previous_j = previous_momentum = 0.0
            for t in (0.0001, 0.002, 0.0059, 0.006, 0.0061, 0.009, 0.012, 0.05):
                with self.subTest(t=t, lo=lo, hi=hi):
                    q = min(1.0, t / 0.006)
                    free = 0.1 * q * q * (3 - 2 * q)
                    deficit = (hi - lo) * (free - wall.cell_average_m_s(t, lo, hi))
                    j = cumulative_impulse_pa_s(t, lo) - cumulative_impulse_pa_s(t, hi)
                    self.assertAlmostEqual(j, deficit, delta=1e-17)
                    self.assertAlmostEqual(
                        j - previous_j, deficit - previous_momentum, delta=2e-17
                    )
                    previous_j, previous_momentum = j, deficit

    def test_time_derivative_recovers_stress(self):
        for t, y in (
            (0.001, 0.0001),
            (0.004, 0.001),
            (0.006, 0.002),
            (0.008, 0.00001),
            (0.012, 0.025),
        ):
            h = t * 1e-5
            a, b, c, d = (cumulative_impulse_pa_s(t + i * h, y) for i in (-2, -1, 1, 2))
            slope = (8 * (c - b) - (d - a)) / (12 * h)
            self.assertAlmostEqual(slope / shear_pa(t, y), 1, delta=2e-10)

    def test_zero_time_wall_limit_and_remote_tail(self):
        for f in (shear_pa, cumulative_impulse_pa_s):
            for depth in (0, 1e-12, 0.003, 1e308):
                self.assertEqual(f(0, depth), 0)
            for t in (0.003, 0.006, 0.012):
                self.assertTrue(math.isclose(f(t, 1e-18), f(t, 0), rel_tol=1e-14))
                self.assertEqual(f(t, 1e308), 0)
            for side in (0, math.inf):
                self.assertTrue(
                    math.isclose(
                        f(math.nextafter(0.006, side), 0.001),
                        f(0.006, 0.001),
                        rel_tol=2e-14,
                    )
                )

    def test_reject_nonphysical_inputs_including_at_rest(self):
        for f in (shear_pa, cumulative_impulse_pa_s):
            for bad in (-0.01, math.inf, math.nan):
                with self.assertRaisesRegex(ValueError, "time"):
                    f(bad, 0)
                with self.assertRaisesRegex(ValueError, "depth"):
                    f(0, bad)


if __name__ == "__main__":
    unittest.main()
