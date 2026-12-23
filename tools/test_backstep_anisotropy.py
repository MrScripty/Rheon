"""Analytic and tabulated checks of pointwise scalar eddy-viscosity fits."""

from contextlib import redirect_stdout
import csv
from dataclasses import replace
from io import StringIO
import math
import unittest
from unittest.mock import patch

import backstep_anisotropy as anisotropy
from backstep_reference import ProfilePoint


def sample(y, u, v, n=0.0, shear=0.0):
    return ProfilePoint(y, u, v, 0.1 + n, 0.1 - n, -shear, 0, 0, 0, 0)


def quadratic():
    # Divergence-free U=x²+3y, V=-2xy+2x, A=4x, B=5-2y and νt=.001.
    return {
        x: tuple(
            sample(y, x * x + 3 * y, 2 * x * (1 - y), -0.004 * x, 0.001 * (5 - 2 * y))
            for y in (0.1, 0.15, 0.2, 0.3, 0.4)
        )
        for x in (1, 1.5, 2, 3, 4)
    }


class FitTests(unittest.TestCase):
    def test_closest_joint_fit_is_orthogonal_to_remaining_error(self):
        # Projection of (1, 2) onto (-1, 1) is (-1/2, 1/2).
        r = anisotropy.fit(1, 2, 1, 1, 0)
        self.assertAlmostEqual(r["best_nu_m2_s"], 0.5)
        self.assertAlmostEqual(r["best_normal_pa"], -0.5)
        self.assertAlmostEqual(r["best_shear_pa"], 0.5)
        self.assertAlmostEqual(r["normal_residual_pa"], 1.5)
        self.assertAlmostEqual(r["shear_residual_pa"], 1.5)
        self.assertAlmostEqual(r["residual_fraction"], math.sqrt(0.9))
        self.assertEqual(r["shear_nu_m2_s"], 2)
        self.assertEqual(r["shear_fit_normal_pa"], -2)
        self.assertIs(r["normal_wrong_sign"], True)
        self.assertIs(r["shear_wrong_sign"], False)

    def test_negative_shear_fit_remains_visible_but_joint_fit_is_nonnegative(self):
        r = anisotropy.fit(3, -4, 3, 4, 0)
        self.assertEqual(r["best_nu_m2_s"], 0)
        self.assertEqual(r["shear_nu_m2_s"], -1)
        self.assertEqual(r["residual_pa"], 5)
        self.assertEqual(r["residual_fraction"], 1)
        self.assertIs(r["normal_wrong_sign"], True)
        self.assertIs(r["shear_wrong_sign"], True)

    def test_zero_strain_and_zero_measurement(self):
        r = anisotropy.fit(3, 4, 0, 0, 0)
        self.assertIsNone(r["best_nu_m2_s"])
        self.assertIsNone(r["shear_nu_m2_s"])
        self.assertIsNone(r["shear_fit_normal_pa"])
        self.assertEqual(r["residual_pa"], 5)
        zero = anisotropy.fit(0, 0, 1, 1, 0)
        self.assertEqual(zero["best_nu_m2_s"], 0)
        self.assertIsNone(zero["residual_fraction"])

    def test_printed_precision_limits_sign_and_shear_inference(self):
        for b in (0.001, -0.001, math.nextafter(0.001, 1)):
            r = anisotropy.fit(0.000005, -1, 1, b, 0.001)
            self.assertIsNone(r["normal_wrong_sign"])
            self.assertIsNone(r["shear_wrong_sign"])
            self.assertIsNone(r["shear_nu_m2_s"])
        r = anisotropy.fit(0.00001, -1, 1, 0.0011, 0.001)
        self.assertIs(r["normal_wrong_sign"], True)
        self.assertIs(r["shear_wrong_sign"], True)
        self.assertAlmostEqual(r["shear_nu_m2_s"], -1 / 0.0011)

    def test_invalid_input(self):
        for invalid in [
            (math.nan, 0, 0, 0, 0),
            (0, 0, 0, math.inf, 0),
            (0, 0, 0, 0, -1),
        ]:
            with self.assertRaises(ValueError):
                anisotropy.fit(*invalid)


class StencilTests(unittest.TestCase):
    def test_nonuniform_quadratic_recovery_and_independent_axes(self):
        profiles = quadratic()
        profiles[0] = ()  # No common measurements across the vertical step.
        rows = list(anisotropy.rows(profiles))
        self.assertEqual(len(rows), 9)
        for r in rows:
            self.assertEqual((r["x_stencil"], r["y_stencil"]), ("centered", "centered"))
            self.assertAlmostEqual(r["divergence_s_inv"], 0)
            self.assertAlmostEqual(r["a_s_inv"], 4 * r["x"])
            self.assertAlmostEqual(r["b_s_inv"], 5 - 2 * r["y"])
            self.assertAlmostEqual(r["best_nu_m2_s"], 0.001)
            self.assertAlmostEqual(r["shear_nu_m2_s"], 0.001)
            self.assertAlmostEqual(r["residual_pa"], 0)
            self.assertEqual(
                r["stencils"], (4 if r["x"] == 2 else 3) * (4 if r["y"] == 0.2 else 3)
            )
        cases = list(anisotropy.rows(profiles, stencils=True))
        self.assertEqual(len(cases), 100)
        wide = [c for c in cases if c["x_stencil"] == c["y_stencil"] == "wide"]
        self.assertEqual(len(wide), 1)
        self.assertAlmostEqual(wide[0]["a_s_inv"], 8)
        self.assertAlmostEqual(wide[0]["b_s_inv"], 4.6)
        self.assertAlmostEqual(wide[0]["residual_pa"], 0)

    def test_rounding_bound_includes_nonzero_weight_on_center_sample(self):
        grid = (1, 2, 4)
        # Weights -2/3, 1/2, 1/6 multiply opposite half-digit shifts.
        pts = tuple(
            sample(y, shift, -shift)
            for y, shift in zip(grid, (-0.0005, 0.0005, 0.0005), strict=True)
        )
        d = anisotropy.derivatives(grid, pts, 1)
        self.assertAlmostEqual(d["centered"].rounding, 0.001 * 2 / 3)
        self.assertAlmostEqual(d["centered"].du, d["centered"].rounding)
        self.assertAlmostEqual(d["centered"].dv, -d["centered"].rounding)
        self.assertAlmostEqual(d["backward"].rounding, 0.001)
        self.assertAlmostEqual(d["forward"].rounding, 0.0005)
        with self.assertRaises(ValueError):
            anisotropy.derivatives(grid, pts, 0)

    def test_local_measurements_at_peak_shear(self):
        # Driver & Seegmiller Table C.5, x/H=4, y/H=0.4 and four neighbors.
        center = replace(
            sample(0.4, 0.052, -0.068), uu=0.03292, vv=0.01895, uv=-0.01202
        )
        low = sample(0.3, -0.057, -0.046)
        high = sample(0.5, 0.169, -0.082)
        profiles = {
            3: (low, sample(0.4, -0.066, -0.014), high),
            4: (low, center, high),
            5: (low, sample(0.4, 0.204, -0.097), high),
        }
        (r,) = anisotropy.rows(profiles)
        self.assertAlmostEqual(r["divergence_s_inv"], -0.045)
        self.assertAlmostEqual(r["a_s_inv"], 0.315)
        self.assertAlmostEqual(r["b_s_inv"], 1.0885)
        self.assertAlmostEqual(r["normal_pa"], 0.006985)
        self.assertAlmostEqual(r["shear_pa"], 0.01202)
        self.assertAlmostEqual(r["gradient_rounding_s_inv"], 0.0055)
        self.assertIs(r["all_normal_wrong_sign"], True)
        self.assertIs(r["all_shear_wrong_sign"], False)
        self.assertGreater(r["min_residual_pa"], r["normal_pa"])
        self.assertLess(r["min_residual_pa"], r["residual_pa"])
        self.assertGreater(r["max_residual_pa"], r["residual_pa"])
        # Reversing the upstream slope can remove a sign conflict for
        # individual stencils even if the centered slope keeps its sign.
        profiles[3] = (low, sample(0.4, 0.3, -0.014), high)
        (changed,) = anisotropy.rows(profiles)
        self.assertIs(changed["normal_wrong_sign"], True)
        self.assertIs(changed["all_normal_wrong_sign"], False)

    def test_nonmatching_or_unordered_heights_rejected(self):
        for invalid in ((), tuple(reversed(quadratic()[1]))):
            with self.assertRaises(ValueError):
                list(anisotropy.rows({**quadratic(), 1: invalid}))
        with self.assertRaises(ValueError):
            list(anisotropy.rows({1: (), 2: ()}))

    def test_cli_can_report_all_pairs_or_one_row_per_location(self):
        for flags, count in [([], 9), (["--stencils"], 100)]:
            out = StringIO()
            with (
                patch("backstep_growth.load", return_value=quadratic()),
                patch("sys.argv", ["anisotropy", "reference", *flags]),
                redirect_stdout(out),
            ):
                anisotropy.main()
            records = list(csv.DictReader(StringIO(out.getvalue())))
            self.assertEqual(len(records), count)
            self.assertEqual("min_residual_pa" in records[0], not flags)


if __name__ == "__main__":
    unittest.main()
