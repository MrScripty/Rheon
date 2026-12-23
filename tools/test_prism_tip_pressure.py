"""Independent pressure traces for the two Y tips of a rotated prism."""

import math
import unittest

import numpy as np

import prism_tip_pressure as tip
from test_prism_corner_pressure import _fixture


class TipPressureTests(unittest.TestCase):
    def test_no_slip_null_spaces(self):
        # Both the angular stream function and its derivative vanish on
        # the wall. The parity of the pressure is opposite that of psi.
        for exponent, odd_p in ((tip._ODD, True), (tip._EVEN, False)):
            self.assertTrue(0.0 < exponent < 1.0)
            modes = np.array([exponent - 1, exponent + 1])
            for angle in (-0.75 * math.pi, 0.75 * math.pi):
                a = modes * angle
                if odd_p:
                    matrix = [np.cos(a), -modes * np.sin(a)]
                else:
                    matrix = [np.sin(a), modes * np.cos(a)]
                self.assertAlmostEqual(np.linalg.det(matrix), 0, places=11)

    def test_signed_integral_with_one_odd_and_one_even_mode(self):
        y, x = np.indices((10, 10), dtype=float) - 4.25
        y += 0.37
        r = np.hypot(x, y)
        angle = np.arctan2(x, y)
        # Independent roots, unnormalised radial amplitudes.
        a, b = 0.544483736782464 - 1, 0.9085291898461 - 1
        odd = r**a * np.sin(a * angle)
        even = r**b * np.cos(b * angle)
        for radius in (1.25, 2.0):
            expected = (
                -math.sqrt(2)
                * math.sin(a * 3 * math.pi / 4)
                * radius ** (a + 1)
                / (a + 1)
            )
            for offset, nuisance in ((0, 0), (153, 2.5)):
                p = odd + nuisance * even + offset
                # Values in the solid and in the unresolved centre are irrelevant.
                p[(y <= -abs(x)) | (r < 1)] = np.nan
                for outer in (3, 4):
                    result = tip._fit(x, y, p, outer, radius)["modes"]
                    self.assertAlmostEqual(result["force_per_h"], expected, places=10)
                    self.assertLess(result["rms_pa"], 1e-11)

    def test_affine_field_on_both_tips_has_the_right_sign_and_scale(self):
        for shift in (-0.25, 0, 0.25):
            run, field, data, _ = _fixture(shift)
            # p_ref = 2 - x, p_run = p_ref + 3x + 4y. Four straight
            # segments of length 2h each contribute -dp/dx * h^2.
            unit = 4 / run["n"] ** 2
            loads = {"two": dict(direct_n=unit, solver_n=-2 * unit, fitted_n=unit)}
            result = tip.compare(run, field, data, loads)
            for ring in ("ring3", "ring4"):
                for method in ("linear", "modes"):
                    self.assertAlmostEqual(result[ring]["fitted"][method]["error_n"], 0)
                    self.assertAlmostEqual(
                        result[ring]["solver"][method]["error_n"], -3 * unit
                    )

    def test_reject_incomplete_or_nonfinite_samples(self):
        run, field, data, _ = _fixture(0)
        for change in (
            dict(n=16),
            dict(shape="square"),
            dict(shift_x_cells=1),
            dict(steps=9),
        ):
            with self.assertRaises(ValueError):
                tip.compare(run | change, field, data, {})
        x = np.arange(-3, 4)
        for p in (x, np.full(x.shape, np.nan)):
            with self.assertRaises(ValueError):
                tip._fit(x, np.ones_like(x), p, 4, 2)
