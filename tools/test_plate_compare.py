"""Analytical slab, thickness and budget checks for the plate CSV reader."""

import csv
import math
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import plate_compare as compare
from plate_reference import Profile


# Define the driver layout independently. A snapshot has four streamwise
# columns of four samples each and covers two accepted intervals of 0.25 s.
_FIELDS = (
    "nx ny height re_l k_inf omega_inf dt_max lid donor time steps retries "
    "dt_min dt_peak div_max courant k_defect omega_defect work molecular "
    "uncapped produced k_in k_out k_wall k_sink k_before k_after wall_drag "
    "x_index y_index u v k omega p"
).split()


def _rows(matched="true", turbulent=True):
    k = 0.125 if turbulent else 0
    result = []
    for sample in (1, 2):
        for x, first in enumerate([0.25, 0.5, 0.25, 0.5]):
            for y, u in enumerate([first, 0.75, 1.0, 1.0]):
                values = (
                    4,
                    4,
                    0.5,
                    2048,
                    k,
                    10,
                    0.25,
                    "false",
                    "true",
                    0.5 * sample,
                    sample * 2,
                    0,
                    0.25,
                    0.25,
                    1e-12,
                    0.4,
                    0,
                    0,
                    0.5 + 2 * k,
                    0.5,
                    2 * k,
                    k,
                    k / 2,
                    k / 2,
                    -k / 4,
                    0.75 * k,
                    k,
                    k,
                    1e-4,
                    x,
                    y,
                    u,
                    0.0,
                    k,
                    20,
                    0.2 * x,
                )
                row = dict(zip(_FIELDS, values, strict=True))
                if matched is not None:
                    row["matched"] = matched
                result.append(row)
    return result


def _dns(target=104.0, tau=40.0):
    # u_tau/U_inf = 1/16, dy+ = 16. Linear through y+=16, then flat.
    return (Profile(target, tau, 1 / 128, 1.5, (0.0, 16.0, 80.0), (0.0, 16.0, 16.0)),)


class PlateComparisonTests(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.case = self.root / "plate.csv"
        self.output = self.root / "out"

    def write(self, rows):
        with self.case.open("w", newline="") as stream:
            writer = csv.DictWriter(stream, list(rows[0]))
            writer.writeheader()
            writer.writerows(rows)
        return self.case

    def test_multiple_crossings_profile_weights_and_endpoint_friction(self):
        run = compare.read(self.write(_rows()), expected_samples=2)
        self.assertTrue(run.config["matched"])
        self.assertEqual(run.samples[0].columns[2][1].u, 0.75)
        rows = compare.tables(run, _dns())
        for entry in rows["history"]:
            self.assertEqual(entry["interval_steps"], 2)
            self.assertEqual(entry["re_theta_min"], 96)
            self.assertEqual(entry["re_theta_max"], 112)
            self.assertEqual(entry["re_theta_decreases"], 1)
            self.assertEqual(entry["station_count"], 1)
            self.assertEqual(entry["crossings"], 3)
            self.assertEqual(entry["k_balance"], 0)
        self.assertEqual(len(rows["stations"]), 6)
        self.assertEqual(len(rows["profiles"]), 12)
        for n, s in enumerate(rows["stations"]):
            self.assertEqual(s["crossing"], 1 + n % 3)
            self.assertEqual(s["crossings"], 3)
            self.assertEqual(s["x"], 0.25 * (n % 3 + 1))
            self.assertTrue(s["edge_reached"])
            self.assertEqual(s["re_theta"], 104)
            self.assertEqual(s["re_theta_sampled"], 108)
            self.assertEqual(s["cf"], 4 * 0.375 / 256)
            self.assertAlmostEqual(s["cf_bias_pct"], -25)
            self.assertEqual(s["cf_slab"], s["cf_ref"])
            self.assertAlmostEqual(s["cf_sampling_pct"], 0)
            self.assertAlmostEqual(s["cf_field_pct"], -25)
            self.assertAlmostEqual(s["u_relative_pct"], 25)
            self.assertAlmostEqual(s["near_u_relative_pct"], 25)
            self.assertEqual(s["near_cells"], 1)
            self.assertEqual(s["cells"], 2)
            self.assertEqual(s["coverage"], 0.8)
            self.assertEqual(s["y_plus_first"], 8)
            self.assertEqual(s["y_plus_last"], 24)
        self.assertEqual([r["u_ref"] for r in rows["profiles"][:2]], [0.5, 1.0])

    def test_exact_stations_once_and_no_partial_slab(self):
        run = compare.read(self.write(_rows()[:16]))
        rows = compare.tables(run, _dns(96.0, 15.0))
        self.assertEqual([r["x"] for r in rows["stations"]], [0.125, 0.625])
        self.assertIsNone(rows["stations"][0]["u_relative_pct"])
        self.assertIsNone(rows["stations"][0]["cf_slab"])
        self.assertIsNone(rows["stations"][0]["cf_field_pct"])
        self.assertEqual(rows["profiles"], [])
        self.assertEqual(compare.tables(run, _dns(120.0))["stations"], [])

    def test_curved_reference_splits_sampling_and_velocity_error(self):
        run = compare.read(self.write(_rows()[:16]))
        # Kink at y+ = 8 gives a first-slab average of 6 in wall units.
        # The simulated velocity there is exactly 6/16. The entire bias
        # in the linear wall stencil arises from sampling.
        profile = Profile(
            104.0, 40.0, 1 / 128, 1.5, (0.0, 8.0, 16.0, 80.0), (0.0, 8.0, 8.0, 16.0)
        )
        for row in compare.tables(run, (profile,))["stations"]:
            self.assertAlmostEqual(row["cf_sampling_pct"], -25)
            self.assertAlmostEqual(row["cf_field_pct"], 0)
            self.assertAlmostEqual(row["cf_sampling_pct"], row["cf_bias_pct"])

    def test_retains_freestream_acceleration_and_missing_edge(self):
        data = _rows()
        data[3]["u"] = 1.125
        data[7]["u"] = 0.98
        rows = compare.tables(compare.read(self.write(data)), _dns())
        self.assertEqual(rows["history"][0]["u_top_min"], 0.98)
        self.assertEqual(rows["history"][0]["u_top_max"], 1.125)
        a, b = rows["streamwise"][:2]
        self.assertEqual(a["re_theta"], 60.0)
        self.assertTrue(a["edge_reached"])
        self.assertFalse(b["edge_reached"])
        self.assertIsNone(b["delta99"])

    def test_zero_k_control_has_no_turbulent_station_or_profile(self):
        path = self.write(_rows(matched=None, turbulent=False))
        tables = compare.report([path], _dns(), self.output)
        self.assertFalse(tables["history"][0]["matched"])
        self.assertEqual(len(tables["streamwise"]), 8)
        for name in ("stations", "profiles"):
            with (self.output / (name + ".csv")).open() as stream:
                reader = csv.DictReader(stream)
                self.assertIn("crossings", reader.fieldnames)
                self.assertEqual(list(reader), [])

    def test_legacy_or_explicit_unmatched_uses_original_strain(self):
        for flag in (None, "false"):
            rows = _rows(matched=flag)
            for row in rows:
                row["work"] = 0.625
            run = compare.read(self.write(rows))
            self.assertFalse(run.config["matched"])
            self.assertEqual(run.samples[0].stats["work"], 0.625)

    def test_reject_data_inconsistent_with_the_reported_step(self):
        for key, value, problem in [
            ("time", 1.5, "mistimed"),
            ("steps", 2, "cumulative steps"),
            ("retries", 15, "retries"),
            ("dt_min", 0.24, "durations"),
            ("div_max", 1.01e-7, "projection"),
            ("courant", 0.951, "stability"),
            ("omega_defect", 1.0, "scalar defect"),
            ("k_before", 0.3, "Discontinuous"),
            ("k_after", 0.3, "Mean k"),
            ("k_wall", 0.1, "sign"),
            ("k_out", 0.2, "Unbalanced"),
            ("work", 0.8, "matched strain"),
            ("uncapped", 0.01, "production limiter"),
            ("lid", "0", "boolean"),
            ("matched", "false", "configuration"),
        ]:
            rows = _rows()
            for row in rows[16:]:
                row[key] = value
            with self.subTest(key=key), self.assertRaisesRegex(ValueError, problem):
                compare.read(self.write(rows))

    def test_reject_incomplete_or_inconsistent_fields(self):
        for key, value, problem in [
            ("x_index", 2, "misplaced"),
            ("y_index", 1, "misplaced"),
            ("matched", "false", "metadata"),
            ("re_l", 4000, "metadata"),
            ("u", math.nan, "Nonfinite"),
            ("omega", 0, "turbulence field"),
            ("k", -1, "turbulence field"),
        ]:
            rows = _rows()
            rows[6][key] = value
            with self.subTest(key=key), self.assertRaisesRegex(ValueError, problem):
                compare.read(self.write(rows))
        with self.assertRaisesRegex(ValueError, "Incomplete"):
            compare.read(self.write(_rows()[:-1]))
        with self.assertRaisesRegex(ValueError, "sample count"):
            compare.read(self.write(_rows()[:16]), expected_samples=2)

    def test_report_rejects_collision_before_writing(self):
        path = self.write(_rows())
        with self.assertRaisesRegex(ValueError, "unique case"):
            compare.report([path, path], _dns(), self.output)
        self.assertFalse(self.output.exists())
        alias = self.root / "history.csv"
        path.rename(alias)
        with self.assertRaisesRegex(ValueError, "overwrite"):
            compare.report([alias], _dns(), self.root)
        self.assertEqual(len(compare.read(alias).samples), 2)

    def test_report_rejects_output_link_before_writing(self):
        path = self.write(_rows())
        self.output.mkdir()
        try:
            (self.output / "stations.csv").symlink_to(path)
        except (OSError, NotImplementedError) as error:
            self.skipTest(str(error))
        with self.assertRaisesRegex(ValueError, "independent report file"):
            compare.report([path], _dns(), self.output)
        self.assertFalse((self.output / "history.csv").exists())
        self.assertEqual(len(compare.read(path).samples), 2)


if __name__ == "__main__":
    unittest.main()
