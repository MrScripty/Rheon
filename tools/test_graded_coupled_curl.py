"""Analytical tests of the weighted stress curl on nonuniform samples."""

from itertools import product
import unittest

import graded_coupled_curl as source


class CurlTests(unittest.TestCase):
    def field(self, function, x=(-2, -1.7, 0, 0.8, 1), y=(-0.1, 0.4, 0.6, 0.9)):
        data = {(a, b): function(a, b) for a, b in product(x, y)}
        return source.curl(data, source.weights(x), source.weights(y))

    def test_affine_stresses_give_zero_and_bilinear_normal_is_exact(self):
        # For N = 3xy + x - 2y and S = xy + 4x the curl is 2*3.
        for k in (0, 3):
            terms = self.field(lambda x, y: (k * x * y + x - 2 * y, x * y + 4 * x))
            for actual, expected in zip(terms, (2 * k, 0, 0), strict=True):
                self.assertAlmostEqual(actual, expected, places=12)

    def test_shear_slope_jumps_are_opposite_on_the_two_axes(self):
        # The second derivative of |x-a| is a point mass of weight 2.
        # With unit-integral test functions, each term samples the
        # corresponding kernel at the slope change.
        _, sx, sy = self.field(lambda x, y: (0, abs(x) + 2 * abs(y - 0.4)))
        self.assertAlmostEqual(sx, 2 * 30 * (2 / 3) ** 2 * (1 / 3) ** 2 / 3)
        self.assertAlmostEqual(sy, -4 * 30 / 16)

    def test_quadratic_source_converges_on_graded_refinement(self):
        # S = 2x² + 3y² gives Sxx = 4 and -Syy = -6. Linear
        # interpolation introduces curvature error on a sampled grid.
        previous = None
        for n in (8, 16, 32, 64):
            knots = [(i / n) ** 2 for i in range(n + 1)]
            _, x, y = self.field(lambda a, b: (0, 2 * a * a + 3 * b * b), knots, knots)
            error = max(abs(x - 4), abs(y + 6))
            if previous is not None:
                self.assertLess(error, previous / 3)
            previous = error
        self.assertLess(error, 0.00005)

    def test_paired_omissions_use_the_same_stations_and_heights(self):
        data = samples()
        rows = list(source.windows(data))
        source.check_windows(rows, "fixture")
        self.assertEqual(len(rows), 90)
        for r in rows:
            if r["x0"] == 1.5 and r["x1"] == 5.5:
                self.assertEqual(r["grids"], 36 if r["y0"] == 0.2 else 66)
            k = 0 if r["state"] == "measured" else (1 if r["law"] == "linear" else -2)
            for key in ("error_per_s2", "min_error_per_s2", "max_error_per_s2"):
                self.assertAlmostEqual(r[key], 2 * k, places=11)
        with self.assertRaisesRegex(ValueError, "Incomplete"):
            source.check_windows(rows[:-1], "fixture")

    def test_reject_mismatched_reference_and_coverage(self):
        data = samples()
        data["linear"][0]["measured_s"] += 1
        with self.assertRaisesRegex(ValueError, "Inconsistent measured"):
            list(source.windows(data))
        data["linear"].pop(0)
        with self.assertRaisesRegex(ValueError, "Incomplete point"):
            list(source.windows(data))

    def test_applied_and_resolved_shear_keep_their_own_sign_and_coverage(self):
        points = [
            dict(
                r,
                law=law,
                measured_shear_pa=0,
                modeled_pa=r["x"] ** 2,
                combined_shear_pa=-(r["x"] ** 2),
            )
            for law, group in samples().items()
            for r in group
        ]
        rows = list(source.shear_windows(points, ["fixture"]))
        self.assertEqual(len(rows), 90)
        for row in rows:
            self.assertNotIn("normal_per_s2", row)
            value = row["shear_curl_per_s2"]
            if row["source"] == "measured":
                self.assertEqual(value, 0)
            else:
                self.assertGreater(value if row["source"] == "applied" else -value, 0)
        with self.assertRaisesRegex(ValueError, "Incomplete shear"):
            list(source.shear_windows(points[:-1], ["fixture"]))
        points[-1]["measured_shear_pa"] = 1
        with self.assertRaisesRegex(ValueError, "conflicting"):
            list(source.shear_windows(points, ["fixture"]))


def samples():
    rows = []
    for end, x, y in product(
        source.frozen.WINDOWS, source.frozen.STATIONS, source.frozen.HEIGHTS
    ):
        rows.append(
            dict(
                case="fixture",
                start_s=end - 40,
                end_s=end,
                x=x,
                y=y,
                measured_n=0,
                measured_s=y * y,
                linear_n=x * y,
                linear_s=y * y,
                qcr_n=-2 * x * y,
                qcr_s=y * y,
            )
        )
    return {law: [r.copy() for r in rows] for law in ("linear", "qcr2000")}
