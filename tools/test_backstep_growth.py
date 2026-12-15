"""Offline checks of station coverage and piecewise-linear growth diagnostics."""

import csv
from contextlib import redirect_stdout
from io import StringIO
import math
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from backstep_cfl3d import Cfl3d
import backstep_growth as growth
from backstep_reference import ProfilePoint, Reference


def table():
    rows = []
    for n, x in enumerate((0, 1, 1.5, 2, 2.5, 3, 4, 5, 5.5, 6), 4):
        rows.extend(
            (
                f"CASE R.ST0      Station= {n:2}",
                f"X/H=   {x:.1f}",
                "Parallel Wall case, alpha=0 deg.",
                "LR Y/H U/Ur V/Ur uu vv uv uuu uvv vuu vvv",
            )
        )
        lower = (0.1, 0.15, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 1)
        upper = (1.1, 1.15, 1.2, 1.3, 1.4, 1.5, 1.7, 2)
        for i, y in enumerate(lower + upper, 2):
            if x or y > 1:
                rows.append(f"{i} {y} 0.2 -0.1 5 8 -3 -2 3 -1 0")
        rows.append(f"CASE R.ST0      Station= {n:2}")
    return "\n".join(rows).encode("ascii")


EMPTY = Reference((), (), (), {})


class ProfileTests(unittest.TestCase):
    def test_lip_and_downstream_profiles_have_different_coverage(self):
        profiles = growth._parallel(table(), EMPTY)
        self.assertEqual(tuple(profiles), (0, 1, 1.5, 2, 2.5, 3, 4, 5, 5.5, 6))
        self.assertEqual(sum(map(len, profiles.values())), 179)
        self.assertEqual(len(profiles[0]), 8)
        self.assertEqual(profiles[0], profiles[1][-8:])
        self.assertEqual(profiles[0][0].y, 1.1)
        self.assertEqual(profiles[5.5][-1].y, 2)
        self.assertEqual(
            profiles[5.5][0],
            ProfilePoint(
                0.1, 0.2, -0.1, 0.005, 0.008, -0.003, -0.0002, 0.0003, -0.0001, 0
            ),
        )
        self.assertEqual(growth.measured(profiles[5.5])[0], (0.1, 0.2, -0.1, 0.003))

    def test_rejects_wrong_case_rows_and_unphysical_moments(self):
        for old, new in [
            (b"X/H=   2.5", b"X/H=   2.6"),
            (b"alpha=0", b"alpha=6"),
            (b"LR Y/H", b"Y/H"),
            (b"13 1.1 ", b"12 1.1 "),
            (b"14 1.15 ", b"14 1.16 "),
            (b"5 8 -3", b"5 8 -7"),
            (b"5 8 -3", b"-5 -8 -3"),
            (b"0.2 -0.1", b"nan -0.1"),
        ]:
            with self.subTest(old=old), self.assertRaises(ValueError):
                growth._parallel(table().replace(old, new, 1), EMPTY)
        with self.assertRaises(ValueError):
            growth._parallel(table()[:-100], EMPTY)

    def test_detects_disagreement_above_the_lip(self):
        profiles = growth._parallel(table(), EMPTY)
        ref = Reference((), (), (), {1: profiles[1]})
        altered = table().replace(b"14 1.15 0.2", b"14 1.15 0.3")
        with self.assertRaisesRegex(ValueError, "profiles differ at x/H=1"):
            growth._parallel(altered, ref)

    def test_unpinned_local_file_is_rejected_before_parsing(self):
        with (
            TemporaryDirectory() as directory,
            patch("backstep_reference.load", return_value=EMPTY),
        ):
            Path(directory, "bakstp1.dat").write_bytes(table())
            with self.assertRaisesRegex(ValueError, "SHA-256"):
                growth.load(directory)

    def test_match_only_shared_knots_and_flip_signed_covariance(self):
        profiles = growth._parallel(table(), EMPTY)
        u = ((0, 0), (2, 1))
        uv = ((0, 0), (2, -0.02))
        model = Cfl3d((), (), {1: u, 4: u, 10: u}, {1: uv, 6: uv, 10: uv})
        with patch("backstep_cfl3d.load", return_value=model):
            matched = growth.cfl3d(Path("."), profiles)
        self.assertEqual(tuple(matched), (1,))
        self.assertEqual(len(matched[1]), 19)
        for (y, speed, v, stress), p in zip(matched[1], profiles[1], strict=True):
            self.assertEqual(y, p.y)
            self.assertAlmostEqual(speed, y / 2)
            self.assertIsNone(v)
            self.assertAlmostEqual(stress, 0.01 * y)
        stats = growth.metrics(matched[1])
        self.assertAlmostEqual(stats["lip_shear_pa"], 0.01)
        for key in ("lip_v_m_s", "lip_advection_pa", "lip_total_pa"):
            self.assertIsNone(stats[key])
        short = Cfl3d((), (), {1: u}, {1: ((0, 0), (1, -0.01))})
        with patch("backstep_cfl3d.load", return_value=short):
            with self.assertRaisesRegex(ValueError, "Uncovered"):
                growth.cfl3d(Path("."), profiles)

    def test_csv_keeps_blank_fields_for_missing_data(self):
        profiles = growth._parallel(table(), EMPTY)
        u = ((0, 0), (2, 1))
        uv = ((0, 0), (2, -0.02))
        model = Cfl3d((), (), {1: u}, {1: uv})
        out = StringIO()
        with (
            patch.object(growth, "load", return_value=profiles),
            patch("backstep_cfl3d.load", return_value=model),
            patch("sys.argv", ["growth", "experiment", "--cfl3d", "model"]),
            redirect_stdout(out),
        ):
            growth.main()
        rows = list(csv.DictReader(StringIO(out.getvalue())))
        self.assertEqual(len(rows), 11)
        self.assertEqual(rows[0]["source"], "measured")
        self.assertEqual(rows[0]["lip_u_m_s"], "")
        self.assertAlmostEqual(float(rows[1]["lip_total_pa"]), 0.023)
        self.assertEqual(rows[-1]["source"], "cfl3d")
        self.assertEqual(rows[-1]["lip_total_pa"], "")


class MetricTests(unittest.TestCase):
    def test_affine_fields_on_uneven_knots(self):
        result = growth.metrics(
            (y, 0.5 * y, -0.1 * y, 0.01 * y) for y in (0, 0.4, 1.6, 2)
        )
        expected = dict(
            y20_h=0.4,
            y50_h=1,
            y70_h=1.4,
            width_h=1,
            peak_shear_pa=0.02,
            peak_y_h=2,
            shear_integral_pa_h=0.02,
            positive_shear_integral_pa_h=0.02,
            shear_centroid_h=4 / 3,
            lip_u_m_s=0.5,
            lip_v_m_s=-0.1,
            lip_shear_pa=0.01,
            lip_advection_pa=0.05,
            lip_total_pa=0.06,
        )
        self.assertEqual(result.keys(), expected.keys())
        for key, value in expected.items():
            self.assertAlmostEqual(result[key], value, msg=key)

    def test_signed_shear_reversal_splits_inside_interval(self):
        for sign, centroid in [(1, 5 / 3), (-1, 1 / 3)]:
            stats = growth.metrics([(0, 0, None, -sign), (2, 1, None, sign)])
            self.assertEqual(stats["shear_integral_pa_h"], 0)
            self.assertEqual(stats["positive_shear_integral_pa_h"], 0.5)
            self.assertAlmostEqual(stats["shear_centroid_h"], centroid)
        stats = growth.metrics([(0, 0, None, -1), (2, 1, None, 0)])
        self.assertEqual(stats["shear_integral_pa_h"], -1)
        self.assertEqual(stats["positive_shear_integral_pa_h"], 0)
        for key in ("shear_centroid_h", "peak_shear_pa", "peak_y_h"):
            self.assertIsNone(stats[key])

    def test_endpoint_threshold_and_ambiguous_peak(self):
        stats = growth.metrics([(1.1, 0.7, 0, 1), (2, 1, 0, 1)])
        self.assertEqual(stats["y70_h"], 1.1)
        self.assertEqual(stats["peak_shear_pa"], 1)
        for key in ("y20_h", "y50_h", "width_h", "peak_y_h", "lip_total_pa"):
            self.assertIsNone(stats[key])

    def test_reject_ambiguous_crossings_even_with_unique_outer_edges(self):
        for speeds in [(0, 0.6, 0.3, 0.9), (0, 0.5, 0.5, 0.9), (0, 0.5, 0.3, 0.9)]:
            stats = growth.metrics((y, u, 0, 0) for y, u in enumerate(speeds))
            self.assertIsNotNone(stats["y20_h"])
            self.assertIsNotNone(stats["y70_h"])
            self.assertIsNone(stats["y50_h"])
            self.assertIsNone(stats["width_h"])

    def test_invalid_profiles(self):
        first = (0, 0, 0, 0)
        for second in [
            first,
            (-1, 0, 0, 0),
            (1, 0, 0),
            (1, 0, None, 0),
            (1, 0, 0, None),
            (1, math.inf, 0, 0),
            (1, 0, math.nan, 0),
            (1, 0, 0, math.nan),
        ]:
            with self.subTest(second=second), self.assertRaises(ValueError):
                growth.metrics([first, second])
        with self.assertRaises(ValueError):
            growth.metrics([first])


if __name__ == "__main__":
    unittest.main()
