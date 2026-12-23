"""Signed wall loads, nonuniform station profiles and complete case clocks."""

from contextlib import redirect_stderr, redirect_stdout
import csv
import io
from itertools import pairwise
import math
from pathlib import Path
import tempfile
from types import SimpleNamespace as Point
import unittest
from unittest.mock import patch

import graded_backstep_compare as graded


EDGES = (0, 0.125, 0.5, 1, 1.25, 3, 4, 6, 8, 8.75, 9)


def reference():
    # Outside the fixed coverage deliberately give incorrect predictions
    # large errors. The lower and upper taps share one gauge shift.
    return Point(
        friction=[
            Point(x=x, cf=x - 4 if abs(x) >= 0.25 else 99)
            for x in (-4, -3.75, -0.125, 0.125, 0.25, 1, 13, 14)
        ],
        bottom=[
            Point(x=-3.75, cp=6.25 - 100),
            Point(x=-0.25, cp=9.75 - 100),
            Point(x=-0.125, cp=999),
            Point(x=0.25, cp=20.25 - 100),
            Point(x=1, cp=21 - 100),
            Point(x=11, cp=31 - 100),
            Point(x=13, cp=33 - 100 + 3),
            Point(x=14, cp=999),
        ],
        top=[Point(x=0, cp=30 - 100), Point(x=11, cp=41 - 100 + 2)],
        profiles={
            x: [
                Point(y=y, u=(x + 1) * y, v=3 * y - 2 * x)
                for y in (0.125, 0.25, 0.75, 2.5, 8.75, 8.875)
            ]
            for x in (1, 4, 6, 10)
        },
    )


def write(path, header, rows):
    with path.open("w", newline="") as stream:
        writer = csv.writer(stream)
        writer.writerow(header.split(","))
        writer.writerows(rows)


def fixture(path, per_h=2, edges=EDGES):
    path.mkdir()
    write(
        path / "metadata.csv",
        graded.META,
        [(per_h, 14, 0.25, 3, 5, 0.8, len(edges) - 1, edges.index(1))],
    )
    write(
        path / "inlet.csv",
        graded.INLET,
        [
            (j, a, b, int(a >= 1), 0, 1e-6, 10)
            for j, (a, b) in enumerate(pairwise(edges))
        ],
    )
    profiles, walls = [], []
    for t in range(1, 4):
        clock = (4 * t, t)
        delta = 2 * t - 3
        for x in (1, 4, 6, 10):
            for j, (a, b) in enumerate(pairwise(edges)):
                y = 0.5 * (a + b)
                profiles.append(
                    (*clock, x, j, y, (x + 1) * y + delta, 3 * y - 2 * x - 2 * delta)
                )
        for i in range(18 * per_h):
            x = (i + 0.5) / per_h - 4
            cp = x + delta * (x - 11) + 37 * t
            lower = cp + (10 if x < 0 else 20)
            roof = cp + 30
            cf = x - 4 if t == 1 else 3 * (x - 8)
            walls.append((*clock, i, x, lower / 2, roof / 2, cf / 2, 12))
    write(path / "profiles.csv", graded.PROFILES, profiles)
    write(path / "walls.csv", graded.WALLS, walls)


class GradedTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.path = Path(tmp.name) / "coarse"
        fixture(self.path)

    def cli(self, *args):
        out = io.StringIO()
        with patch.object(graded.backstep_reference, "load", return_value=reference()):
            with redirect_stdout(out):
                graded.main(["reference", str(self.path), *args])
        return list(csv.DictReader(io.StringIO(out.getvalue())))

    def test_station_interpolation_and_signed_shear_per_snapshot(self):
        first, second, third = self.cli()
        self.assertEqual(
            [first["time"], second["time"], third["time"]], ["1", "2", "3"]
        )
        self.assertEqual(first["case"], "coarse")
        self.assertEqual(first["ny"], "10")
        self.assertEqual(first["height"], "3")
        self.assertEqual(first["step"], "4")
        self.assertEqual(first["cf_count"], "4")
        self.assertEqual(first["cf_total"], "7")
        self.assertEqual(float(first["cf_rms"]), 0)
        self.assertEqual(float(first["cf_min"]), -3.75)
        self.assertEqual(float(first["reattachment"]), 4)
        self.assertEqual(float(second["reattachment"]), 8)
        for x in (1, 4, 6, 10):
            self.assertEqual(first[f"profile_count_{x}"], "4")
            self.assertEqual(first[f"profile_total_{x}"], "6")
            self.assertAlmostEqual(float(first[f"u_rms_{x}"]), 1)
            self.assertAlmostEqual(float(first[f"v_rms_{x}"]), 2)

    def test_mean_precedes_nonlinear_scores_and_coverage_is_fixed(self):
        fine = self.path.parent / "fine"
        fixture(fine, 4)
        rows = self.cli(str(fine), "--mean", "1", "2")
        self.assertEqual([r["case"] for r in rows], ["coarse", "fine"])
        for row in rows:
            self.assertEqual((row["first_step"], row["last_step"]), ("4", "8"))
            self.assertEqual((row["first_time"], row["last_time"]), ("1", "2"))
            self.assertEqual(row["sample_count"], "2")
            self.assertEqual(row["cf_count"], "4")
            # Mean shear has its root at 7, whereas the two roots average to 6.
            self.assertEqual(float(row["reattachment"]), 7)
            self.assertEqual(float(row["bracket_width"]), 1 / int(row["x_per_h"]))
            self.assertEqual(row["bottom_cp_count"], "5")
            self.assertEqual(row["top_cp_count"], "2")
            self.assertEqual(row["cp_anchor_x"], "11")
            self.assertAlmostEqual(float(row["bottom_cp_rms"]), 3 / math.sqrt(5))
            self.assertAlmostEqual(float(row["top_cp_rms"]), math.sqrt(2))
            for x in (1, 4, 6, 10):
                self.assertAlmostEqual(float(row[f"u_rms_{x}"]), 0)
                self.assertAlmostEqual(float(row[f"v_rms_{x}"]), 0)

    def test_window_and_coverage_bounds(self):
        for window in ((0, 2), (2, 1), (1, 4)):
            with self.assertRaisesRegex(ValueError, "START"):
                list(graded.compare(reference(), [self.path], window))
        for i, edges in enumerate(((0, 0.6, 1, 4, 8.75, 9), (0, 0.25, 1, 3, 8, 9))):
            path = self.path.parent / f"thin{i}"
            fixture(path, edges=edges)
            with self.assertRaisesRegex(ValueError, "Y coverage"):
                list(graded.compare(reference(), [path]))

    def test_corrupt_and_incomplete_histories_even_outside_window(self):
        for name, index, column, value, error in [
            ("metadata", 1, 0, 1, "X coverage"),
            ("metadata", 1, 1, 13, "X coverage"),
            ("metadata", 1, 7, 2, "Invalid inlet"),
            ("inlet", 1, 1, 0.1, "Invalid inlet"),
            ("inlet", 2, 3, 1, "Invalid inlet"),
            ("inlet", 4, 1, 1.01, "Invalid inlet"),
            ("profiles", 1, 2, 4, "Invalid profile"),
            ("profiles", 2, 3, 0, "Invalid profile"),
            ("profiles", 2, 4, 0.7, "Invalid profile"),
            ("profiles", 41, 0, 4, "increasing"),
            ("profiles", -1, 5, "inf", "Nonfinite"),
            ("walls", 1, 0, 5, "Invalid wall"),
            ("walls", 1, 1, 2, "Invalid wall"),
            ("walls", 1, 3, -3.6, "Invalid wall"),
            ("walls", -1, 7, "nan", "Nonfinite"),
            ("walls", 0, 7, "wrong", "Unexpected header"),
            ("profiles", -1, None, None, "Missing or malformed"),
            ("walls", -1, None, None, "Missing or malformed"),
        ]:
            with self.subTest(name=name, index=index, column=column):
                file = self.path / f"{name}.csv"
                original = file.read_text()
                rows = list(csv.reader(io.StringIO(original)))
                if column is None:
                    del rows[index]
                else:
                    rows[index][column] = value
                with file.open("w", newline="") as stream:
                    csv.writer(stream).writerows(rows)
                try:
                    with self.assertRaisesRegex(ValueError, error):
                        list(graded.compare(reference(), [self.path], (1, 1)))
                finally:
                    file.write_text(original)

    def test_cli_rejects_extra_records_without_partial_output(self):
        second = self.path.parent / "second"
        fixture(second)
        with (second / "walls.csv").open("a") as stream:
            stream.write("extra\n")
        out, err = io.StringIO(), io.StringIO()
        with patch.object(graded.backstep_reference, "load", return_value=reference()):
            with (
                redirect_stdout(out),
                redirect_stderr(err),
                self.assertRaises(SystemExit),
            ):
                graded.main(["reference", str(self.path), str(second)])
        self.assertEqual(out.getvalue(), "")
        self.assertIn("Extra snapshot records", err.getvalue())


if __name__ == "__main__":
    unittest.main()
