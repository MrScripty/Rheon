"""Check clearance interpolation, accepted work and patch correspondence."""

import csv
import io
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from bracket_alignment import QUANTITIES, compare, study
from bracket_alignment_inputs import UNDERSIDE, WORK, read_work, wall_distances
from compare_bracket_walls import FIELDS, STENCIL_FIELDS, UNIT_FIELDS


def fixture(spec, split):
    edge, wall, axis, x = spec
    # Piecewise linear clearance response with a known shift effect.
    force = 5 + (1 if x < 0 else -3)*x + (2 if x % 1 else 0)
    rows = []
    for window in ("startup", "hold"):
        row = dict.fromkeys(QUANTITIES, force if window == "hold" else -force)
        rows.append(dict(row, edge=edge, wall=wall, axis=axis, offset=x, window=window))
    return (split, 1.), rows


class AlignmentTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.path = Path(directory.name)/"data.csv"
        self.runs = [(16, "planar", "" if x == 0 else "z", x) for x in (1., 0., -.25, -1., .5)]

    @patch("bracket_alignment.read_run", fixture)
    def test_signed_local_controls_and_clearance(self):
        rows = list(csv.DictReader(io.StringIO(study(self.runs, .5, as_csv=True))))
        self.assertEqual(len(rows), 10)
        for row in rows:
            x = float(row["offset"])
            self.assertEqual(row["axis"], "z")
            self.assertAlmostEqual(float(row["clearance_low_m"]), .28+x/16)
            self.assertAlmostEqual(float(row["clearance_high_m"]), .28-x/16)
            expected = 2 if row["window"] == "hold" else -2
            for key in QUANTITIES:
                self.assertEqual(float(row["delta_"+key]), expected if x % 1 else 0.)
        self.assertIn("Bracket alignment", study(self.runs, .5, html=self.path))
        self.assertNotIn("__ALIGNMENT_DATA__", self.path.read_text())
        with self.assertRaises(FileExistsError):
            study(self.runs, .5, html=self.path)

    @patch("bracket_alignment.read_run", fixture)
    def test_every_axis_and_method_needs_its_own_controls(self):
        for inputs in [[], self.runs[1:], self.runs[:1]+self.runs[2:],
                       self.runs+self.runs, self.runs+[(16, "planar", "y", .25)],
                       self.runs+[(16, "full-cell", "z", .5)],
                       self.runs+[(32, "planar", "", 0.)]]:
            with self.subTest(inputs=inputs), self.assertRaises(ValueError):
                compare(inputs, .5)
        with self.assertRaises(ValueError):
            compare(self.runs, float("nan"))
        for count in (0, 9):
            with self.assertRaisesRegex(ValueError, "concurrent readers"):
                compare(self.runs, .5, jobs=count)

    def test_accepted_protocol_must_match(self):
        outputs = [fixture(self.runs[0], .5), fixture(self.runs[1], .25)]
        with patch("bracket_alignment.read_run", side_effect=outputs):
            with self.assertRaisesRegex(ValueError, "clocks"):
                compare(self.runs, .5)

    def work(self, **alter):
        with self.path.open("w", newline="") as source:
            writer = csv.DictWriter(source, fieldnames=WORK)
            writer.writeheader()
            for i in (1, 2):
                row = dict.fromkeys(WORK, 0)
                row.update(step=i, time_s=.5*i, dt_s=.5, edge=16, offset_y_cells=-.75,
                           kinetic_before_j=2, kinetic_after_j=1.625, dissipation_w=1.,
                           work_budget_w=1e-12, arithmetic_budget_j=1e-12)
                if i == 2:
                    row.update(alter)
                writer.writerow(row)
        return read_work(self.path)

    def test_work_accounts_for_prescribed_input_and_explicit_remainder(self):
        result = self.work(kinetic_after_j=2.625, prescribed_work_j=1.)
        self.assertEqual(result.shift, (0., -.75/16, 0.))
        self.assertEqual(result.axis, "y")
        self.assertEqual(result.power, [1., 1.])
        for key, value in (("kinetic_after_j", 1.), ("kinetic_after_j", 3.),
                           ("identity_error_j", 1e-10), ("work_error_w", 1e-8),
                           ("edge", 32), ("offset_x_cells", 1.), ("offset_y_cells", -.5),
                           ("step", 3), ("dissipation_w", -1.), ("prescribed_work_j", "NaN")):
            with self.subTest(key=key), self.assertRaises(ValueError):
                self.work(**{key: value})

    def test_match_stencil_to_position_and_patch_number(self):
        case = SimpleNamespace(edge=16, method="planar", history={"time": [1.]})
        patch = (123, (.25, .21, .5, 0., -.2552, 0.), UNDERSIDE, 1, .2552)
        header = ("time_s", "patch", "cell", *FIELDS, "magnitude_pa", *UNIT_FIELDS, *STENCIL_FIELDS)
        row = [1., 0, 123, .25, .21, .5, 0., -1., 0., .2552, 0., 0., 0., 0.,
               4, 2, 8, .05375, 0., 0., .05375, "full", ""]

        def distances(data):
            with self.path.open("w", newline="") as stream:
                csv.writer(stream).writerows([header, data])
            return wall_distances(self.path, case, [patch])

        self.assertAlmostEqual(distances(row)[UNDERSIDE], .05375)
        for key, value in (("cell", 0), ("patch", 1), ("area_m2", .1), ("sample_j", 3),
                           ("normal_distance_m", .5), ("y_m", .2101), ("wall_stencil", "blend")):
            modified = row.copy()
            modified[header.index(key)] = value
            with self.subTest(key=key), self.assertRaises(ValueError):
                distances(modified)
        case.method = "average"
        with self.assertRaisesRegex(ValueError, "columns disagree"):
            distances(row)
        header += ("wall_method",)
        self.assertAlmostEqual(distances([*row, "average"])[UNDERSIDE], .05375)
        with self.assertRaisesRegex(ValueError, "Expected average wall method"):
            distances([*row, "planar"])


if __name__ == "__main__":
    unittest.main()
