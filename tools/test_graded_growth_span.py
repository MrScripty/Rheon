"""Population covariance checks with independent time and span modes."""

import csv
import math
from pathlib import Path
import tempfile
import unittest

import graded_growth_compare as solver
import graded_growth_span as span
from test_graded_growth_compare import history, reference, write


class SpanTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.run = Path(temp.name) / "case"
        self.path = self.run / "growth_span.csv"

    def check(self, window=2):
        return solver.compare(self.run, reference(), window)

    def read(self):
        with self.path.open(newline="") as stream:
            return list(csv.reader(stream))[1:]

    def test_single_plane_preserves_time_variation_and_resets_each_window(self):
        history(self.run)
        summaries, points = self.check()
        for p in points:
            for name, expected in (("u2", 1), ("v2", 4), ("uv", -2)):
                for part in ("temporal", "plane_time", "resolved"):
                    self.assertAlmostEqual(p[f"{part}_{name}"], expected)
                for part in ("stationary", "span"):
                    self.assertEqual(p[f"{part}_{name}"], 0)
        for r in summaries:
            self.assertAlmostEqual(r["combined_shear_rmse_pa"], 2)
            self.assertAlmostEqual(r["combined_total_rmse_pa"], 2)
            self.assertAlmostEqual(r["combined_peak_shear_pa"], 2 + r["peak_shear_pa"])
            self.assertAlmostEqual(r["resolved_shear_rms_pa"], 2)
        for p in self.check(window=1)[1]:
            self.assertEqual(p["resolved_uv"], 0)
            self.assertEqual(p["combined_shear_pa"], p["modeled_pa"])

    def test_crossed_time_and_span_modes_interpolate_before_products(self):
        # s and z are independent unit-variance signs. The fixture has
        # fluctuations s, -2s. Add plane means and a time-varying pattern
        # proportional to height, so interpolating their squares would fail.
        history(self.run, planes=4)
        rows = self.read()
        for row in rows:
            s = 1 if int(row[1]) == 1 else -1
            z = 1 if int(row[5]) < 2 else -1
            y = float(row[4])
            row[6] = float(row[6]) + z * y * (1 + s)
            row[7] = float(row[7]) + z * y * (-3 + 2 * s)
        write(self.path, span.SPAN, rows)
        summaries, points = self.check()
        for p in points:
            q = p["y"] ** 2
            for name, values in (
                ("temporal", (1, 4, -2)),
                ("stationary", (q, 9 * q, -3 * q)),
                ("plane_time", (1 + q, 4 + 4 * q, -2 + 2 * q)),
                ("span", (2 * q, 13 * q, -q)),
                ("resolved", (1 + 2 * q, 4 + 13 * q, -2 - q)),
            ):
                for field, target in zip(("u2", "v2", "uv"), values, strict=True):
                    self.assertAlmostEqual(p[f"{name}_{field}"], target)
            self.assertAlmostEqual(p["resolved_shear_pa"], 2 + q)
            self.assertAlmostEqual(p["combined_shear_error_pa"], 2.002 + q)
            self.assertAlmostEqual(p["combined_total_pa"], p["mean_total_pa"] + 2 + q)
        for r in summaries:
            ys = [p["y"] for p in points if p["x"] == r["x"]]
            error = math.sqrt(sum((2.002 + y**2) ** 2 for y in ys) / len(ys))
            self.assertAlmostEqual(r["combined_shear_rmse_pa"], error)
            self.assertAlmostEqual(r["combined_total_rmse_pa"], error)
            self.assertAlmostEqual(r["combined_peak_shear_pa"], r["peak_shear_pa"] + 6)
            self.assertEqual(r["combined_peak_y_h"], 2)
            if r["x"] == 0:
                self.assertIsNone(r["lip_resolved_uv"])
            else:
                self.assertAlmostEqual(r["lip_plane_time_uv"], 0)
                self.assertAlmostEqual(r["lip_stationary_uv"], -3)
                self.assertAlmostEqual(
                    r["lip_combined_shear_pa"], r["lip_shear_pa"] + 3
                )

    def test_positive_stationary_covariance_reduces_shear(self):
        history(self.run, planes=4)
        rows = self.read()
        for row in rows:
            sign = (-1) ** int(row[5])
            row[6] = float(row[6]) + sign
            row[7] = float(row[7]) + 2 * sign
        write(self.path, span.SPAN, rows)
        summaries, points = self.check(window=1)
        for p in points:
            self.assertAlmostEqual(p["resolved_shear_pa"], -2)
            self.assertAlmostEqual(p["combined_shear_pa"], p["modeled_pa"] - 2)
        for r in summaries:
            self.assertIsNone(r["combined_peak_shear_pa"])
            self.assertIsNone(r["combined_peak_y_h"])

    def test_bad_span_at_unmeasured_height_invalidates_the_whole_history(self):
        history(self.run, planes=4)
        rows = self.read()
        summaries, points = self.check(window=1)
        for r in summaries + points:
            r.pop("lip_resolved_uv" if "lip_resolved_uv" in r else "resolved_uv")
        for i, bad in enumerate((7, 3, 4, 0, 1, 1, "nan", "0.5")):
            with self.subTest(field=i):
                last = rows[-1].copy()
                last[i] = bad
                write(self.path, span.SPAN, [*rows[:-1], last])
                with self.assertRaises(ValueError):
                    span.enrich(self.run, summaries, points)
                self.assertNotIn("lip_resolved_uv", summaries[0])
                self.assertNotIn("resolved_uv", points[0])
        for bad in (rows[:-1], [*rows, rows[-1]]):
            write(self.path, span.SPAN, bad)
            with self.assertRaises(ValueError):
                self.check()
        self.path.unlink()
        with self.assertRaises(FileNotFoundError):
            self.check()

    def test_unexpected_single_plane_span_is_rejected(self):
        history(self.run)
        write(self.path, span.SPAN, [])
        with self.assertRaisesRegex(ValueError, "single plane"):
            self.check()


if __name__ == "__main__":
    unittest.main()
