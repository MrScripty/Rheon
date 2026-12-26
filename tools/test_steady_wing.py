"""Check the reference flow around a wing on coarse grids.

    python3 -B -m unittest discover -s tools -p test_steady_wing.py
"""

import unittest

import numpy as np

from steady_wing import Section, extrapolate, half_thickness, study


class SteadyWing(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.section = Section()

    def test_the_circle_maps_to_the_outline(self):
        angle = np.linspace(0.01, 2 * np.pi - 0.01, 500)
        z, slope = self.section.points(np.exp(1j * angle))
        off = np.abs(z.imag) - half_thickness(np.clip(z.real, 0, 1))
        self.assertLess(np.abs(off).max(), 1e-7)
        self.assertLess(abs(z.real.min()), 1e-4)
        # The derivative by the angle is i times that by the logarithm.
        h = 1e-5
        ahead, behind = (self.section.points(np.exp(1j * (angle + d)))[0] for d in (h, -h))
        error = np.abs((ahead - behind) / (2 * h) - 1j * slope)
        self.assertLess(error.max(), 1e-6)

    def test_a_level_wing_has_no_lift(self):
        (flow,) = study(self.section, 0, 100, [(120, 80)], 5)
        self.assertLess(abs(flow.lift), 1e-9)
        self.assertGreater(flow.friction, 0.5 * flow.drag)

    def test_lift_changes_sign_with_the_angle(self):
        (up,) = study(self.section, 5, 100, [(120, 80)], 5)
        (down,) = study(self.section, -5, 100, [(120, 80)], 5)
        self.assertAlmostEqual(up.lift, -down.lift, places=9)
        self.assertAlmostEqual(up.drag, down.drag, places=9)
        self.assertGreater(up.lift, 0.2)

    def test_errors_fall_with_the_square_of_the_spacing(self):
        grids = [(120, 75), (180, 112), (240, 150)]
        coarse, middle, fine = study(self.section, 8, 100, grids, 5)
        limit = extrapolate(coarse, fine)[2]
        expected = limit + (coarse.lift - limit) * (120 / 180) ** 2
        self.assertGreater(abs(coarse.lift - limit), 0.002)
        self.assertLess(abs(middle.lift - expected), 0.1 * abs(coarse.lift - limit))


if __name__ == "__main__":
    unittest.main()
