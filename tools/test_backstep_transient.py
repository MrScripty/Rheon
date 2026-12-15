"""Synthetic controls for coverage, signed loads, bilinear profiles and clocks."""

from contextlib import redirect_stdout
import csv
import io
import math
from pathlib import Path
import tempfile
from types import SimpleNamespace as Point
import unittest
from unittest.mock import patch

import backstep_transient as step


def experiment():
    # U and V are bilinear functions of x,y. Both pressures have an
    # arbitrary common shift of -100. Add one known error to each trace.
    return Point(
        friction=[Point(x=x, cf=x - 4) for x in (-4, -1, -0.1, 1, 6, 14)],
        bottom=[
            Point(x=-0.5, cp=9.5 - 100),
            Point(x=0.1, cp=999),
            Point(x=1, cp=21 - 100),
            Point(x=11, cp=31 - 100),
            Point(x=13, cp=33 - 100 + 3),
            Point(x=14, cp=999),
        ],
        top=[Point(x=5, cp=35 - 100), Point(x=11, cp=41 - 100 + 2)],
        profiles={
            x: [
                Point(y=y, u=(x + 2) * y, v=2 * x - 3 * y)
                for y in (0.1, 0.5, 0.75, 5.5, 8.5, 8.7)
            ]
            for x in (1, 4, 6, 10)
        },
    )


def fixture(directory, samples=1, *, moving=False):
    """Generate one cell per H in a 4+14 by 9 duct."""
    with (directory / "metadata.csv").open("w", newline="") as stream:
        out = csv.writer(stream)
        out.writerow(step.META.split(","))
        out.writerow(
            [1, 1, 14, 0.5, samples, "limited", "mg", 1, 1 / 36000, 1, 1, 4, 0.25]
        )
    with (
        (directory / "fields.csv").open("w", newline="") as cells,
        (directory / "walls.csv").open("w", newline="") as panels,
    ):
        fields, walls = csv.writer(cells), csv.writer(panels)
        fields.writerow(step.FIELDS.split(","))
        walls.writerow(step.WALLS.split(","))
        for t in range(1, samples + 1):

            def wall(name, i, j, x, y, cp, cf):
                if moving:
                    cp += (2 * t - 5) * (x - 11)
                    if name == "floor" and t >= 3:
                        cf = 3 * (x - 8)
                # p_cell differs from the surface value.
                walls.writerow(
                    [2 * t, t, name, i, j, x, y, cp / 2, 1234, cf / 2, 0, 0, 0]
                )

            wall("riser", 4, 0, 0, 0.5, -999, -999)
            for i in range(18):
                x = i - 3.5
                if i < 4:
                    wall("plateau", i, 1, x, 1, 10 + x, x - 4)
                else:
                    wall("floor", i, 0, x, 0, 20 + x, x - 4)
                wall("roof", i, 9, x, 9, 30 + x, 99)
                for j in range(1 if i < 4 else 0, 9):
                    y = j + 0.5
                    u, v = (x + 2) * y + t - 1, 2 * x - 3 * y
                    if moving:
                        u, v = (x + 2) * y + 2 * t - 5, v - (2 * t - 5)
                    fields.writerow([2 * t, t, i, j, x, y, u, v, 0.01, 1, 0])


class ScoreTests(unittest.TestCase):
    def test_window_averages_fields_before_rms_and_recovery(self):
        with tempfile.TemporaryDirectory() as directory:
            fixture(Path(directory), 4, moving=True)
            output = io.StringIO()
            with patch.object(
                step.backstep_reference, "load", return_value=experiment()
            ):
                with redirect_stdout(output):
                    step.main(["measurements", directory, "--mean", "2", "3"])
        (mean,) = csv.DictReader(io.StringIO(output.getvalue()))
        self.assertEqual((mean["first_time"], mean["last_time"]), ("2", "3"))
        self.assertEqual((mean["first_step"], mean["last_step"]), ("4", "6"))
        self.assertEqual(mean["sample_count"], "2")
        # At t=2 and t=3 the crossings are 4 and 8. The mean signed
        # friction is ((x-4) + 3(x-8))/2 = 2x-14, with a root at 7.
        self.assertEqual(float(mean["reattachment"]), 7)
        self.assertEqual(float(mean["cf_min"]), -13)
        # Opposite pressure and velocity perturbations cancel.
        self.assertAlmostEqual(float(mean["bottom_cp_rms"]), math.sqrt(3))
        self.assertAlmostEqual(float(mean["top_cp_rms"]), math.sqrt(2))
        for x in (1, 4, 6, 10):
            self.assertEqual(float(mean[f"u_rms_{x}"]), 0)
            self.assertEqual(float(mean[f"v_rms_{x}"]), 0)

    def test_mean_window_bounds_and_incomplete_history(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory)
            fixture(path, 2)
            case = step.metadata(path)
            for window in ((0, 2), (2, 1), (1, 3)):
                with self.assertRaisesRegex(
                    ValueError, "Expected 1 <= START <= END <= 2"
                ):
                    list(step.compare(experiment(), [case], window))
            (last,) = step.compare(experiment(), [case], (2, 2))
            self.assertEqual(last["sample_count"], 1)
            self.assertEqual(last["u_rms_1"], 1)
            walls = path / "walls.csv"
            walls.write_text("\n".join(walls.read_text().splitlines()[:-1]))
            with self.assertRaisesRegex(ValueError, "Missing or malformed row"):
                list(step.compare(experiment(), [case], (1, 2)))

    def test_cli_gauge_wall_signs_and_bilinear_fields(self):
        with tempfile.TemporaryDirectory() as directory:
            fixture(Path(directory), 2)
            output = io.StringIO()
            with patch.object(
                step.backstep_reference, "load", return_value=experiment()
            ):
                with redirect_stdout(output):
                    step.main(["measurements", directory])
        first, second = csv.DictReader(io.StringIO(output.getvalue()))
        self.assertEqual([first["time"], second["time"]], ["1", "2"])
        self.assertEqual(first["cf_count"], "3")
        self.assertEqual(first["cf_total"], "5")
        self.assertEqual(float(first["cf_rms"]), 0)
        self.assertEqual(float(first["cf_min"]), -3.5)
        self.assertEqual(float(first["cf_min_x"]), 0.5)
        self.assertEqual(float(first["reattachment"]), 4)
        self.assertEqual(float(first["bracket_width"]), 1)
        self.assertEqual(first["cp_anchor_x"], "11")
        self.assertEqual(first["bottom_cp_count"], "3")
        self.assertEqual(first["bottom_cp_total"], "4")
        self.assertAlmostEqual(float(first["bottom_cp_rms"]), math.sqrt(3))
        self.assertEqual(first["top_cp_count"], "2")
        self.assertAlmostEqual(float(first["top_cp_rms"]), math.sqrt(2))
        for x in (1, 4, 6, 10):
            self.assertEqual(first[f"profile_count_{x}"], "4")
            self.assertEqual(first[f"profile_total_{x}"], "6")
            self.assertEqual(float(first[f"u_rms_{x}"]), 0)
            self.assertEqual(float(first[f"v_rms_{x}"]), 0)
            self.assertEqual(float(second[f"u_rms_{x}"]), 1)

    def test_common_coverage_uses_coarsest_y_and_shortest_x_extent(self):
        fine = step.Case(Path("a"), 4, 4, 14, 0.1, 1, "limited", "mg")
        short = step.Case(Path("b"), 1, 1, 10, 0.1, 1, "limited", "mg")
        support = step.common_coverage([fine, short])
        self.assertFalse(support.covers(-3.9))
        self.assertFalse(support.covers(0.1))
        self.assertFalse(support.covers(10))
        for c in (fine, short):
            velocity = {(i, j): (1, 0) for i in range(c.nx) for j in range(9 * c.n)}
            scores = step.profile_scores(experiment(), c, support, velocity)
            self.assertEqual(scores["profile_count_1"], 4)
            self.assertEqual(scores["profile_count_10"], 0)
            self.assertIsNone(scores["v_rms_10"])

    def test_no_common_datum_or_clear_recovery(self):
        support = step.Coverage(0.5, 0.5, 9.5)
        trace = [(-3.5, 1), (-0.5, 1)]
        pressure = {"plateau": trace, "floor": [(0.5, 1), (9.5, 1)], "roof": trace}
        for values, recovery in (
            ([1, 2, 3, 4, 5], None),
            ([-1, 1, -3, -2, -1], None),
            ([-1, 1, -3, 0, 1], 3.5),
            ([-1, 1, -3, -2, 2], 4),
            ([-1, -3, 0, 0, 1], None),
        ):
            floor = [(i + 0.5, cf) for i, cf in enumerate(values)]
            floor += [(9.5, values[-1]), (14.5, -999)]
            scores = step.wall_scores(
                experiment(), support, pressure, {"plateau": trace, "floor": floor}
            )
            self.assertEqual(scores["cf_min"], min(values))
            self.assertEqual(scores["reattachment"], recovery)
            self.assertIsNone(scores["bottom_cp_rms"])
            self.assertIsNone(scores["top_cp_rms"])


class SnapshotTests(unittest.TestCase):
    def test_incomplete_duplicate_or_corrupt_histories(self):
        for file, index, column, replacement, error in (
            ("metadata", 1, 7, 5, "Invalid 2DBFS grid"),
            ("fields", 1, 1, 2, "Unexpected wet cell or clock"),
            ("fields", 1, 3, 0, "Unexpected wet cell or clock"),
            ("fields", 1, 4, 2, "Expected grid position"),
            ("fields", 1, 6, math.inf, "Nonfinite snapshot data"),
            ("fields", 1, 8, -1, "Invalid turbulence state"),
            ("fields", -1, None, None, "Missing or malformed row"),
            ("walls", 1, 0, 3, "Wall clock differs"),
            ("walls", 1, 2, "floor", "Expected grid position"),
            ("walls", 1, 2, "other", "Duplicate or invalid wall"),
            ("walls", -1, None, None, "Missing or malformed row"),
            ("walls", 0, 2, "oops", "Unexpected header"),
        ):
            with self.subTest(file=file, column=column, index=index):
                with tempfile.TemporaryDirectory() as directory:
                    path = Path(directory)
                    fixture(path)
                    table = path / f"{file}.csv"
                    with table.open(newline="") as stream:
                        rows = list(csv.reader(stream))
                    if column is None:
                        del rows[index]
                    else:
                        rows[index][column] = replacement
                    with table.open("w", newline="") as stream:
                        csv.writer(stream).writerows(rows)
                    with self.assertRaisesRegex(ValueError, error):
                        list(step.snapshots(step.metadata(path)))


if __name__ == "__main__":
    unittest.main()
