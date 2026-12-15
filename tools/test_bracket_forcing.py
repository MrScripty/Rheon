"""Exercise the time comparison with synthetic audited metadata and small CSVs."""

import csv
import math
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from bracket_forcing import OPEN, compare, substeps


def clock(*ends):
    return [(t, t-previous) for previous, t in zip((0., *ends), ends)]


COARSE = clock(.125, .5, .75, 1.)
FINE = clock(.03125, .125, .25, .375, .5, .5625, .75, .875, 1.)


class ForcingTests(unittest.TestCase):
    def setUp(self):
        root = TemporaryDirectory()
        self.addCleanup(root.cleanup)
        self.folders = [Path(root.name)/str(i) for i in range(4)]
        self.runs = {}
        for i, folder in enumerate(self.folders):
            folder.mkdir()
            method = "edge-strip" if i < 2 else "edge-strip-forced"
            model = (32, method, 8, (0., 0., 0.), .1, .5)
            times = FINE if i % 2 else COARSE
            self.runs[folder] = model, times, [(10, (0., 1., .5))], {"strip_depth_m": .015625}
            if i % 2:
                # Time-weighted fine means by coarse interval are
                # (1,-1), (2,-1), (1,0), (2,-2).
                values = [(4, -1), (0, -1), (2, 0), (2, -3), (2, 0),
                          (-2, -3), (2, 1), (3, -4), (1, 0)]
            elif i == 0:
                values = [(3, -2), (1, 3), (-2, 1), (1, -4)]
            else:
                values = [(2, -1), (2, -1), (1, 0), (2, -2)]
            with (folder/"history.csv").open("w", newline="") as stream:
                writer = csv.writer(stream)
                writer.writerow((*OPEN, "wall_strips"))
                for step, ((t, dt), (p, s)) in enumerate(zip(times, values, strict=True), 1):
                    writer.writerow((step, t, dt, p, s, 0., 0., 0., 0, 8))

    def study(self, *folders):
        # The existing depth and strip suites exercise the full geometry audit.
        with patch("bracket_forcing.read", side_effect=self.runs.__getitem__):
            return compare(*(folders or self.folders))

    def test_first_layer_minimum_must_match_on_all_four_clocks(self):
        for _, _, _, run in self.runs.values():
            run.update(core="all", outer_strips=4, reduced_columns=16, first_layers=3)
        self.assertEqual(self.study()["first_layers"], 3)
        self.runs[self.folders[-1]][3]["first_layers"] = 2
        with self.assertRaisesRegex(ValueError, "Changed grid, wall method"):
            self.study()

    def test_signed_impulses_and_weighted_rms_on_nonuniform_intervals(self):
        run = self.study()
        startup = run["split"]["startup"]
        self.assertEqual((startup["coarse_steps"], startup["fine_steps"]), (2, 5))
        # Pressure differences are +2 and -1 with time weights 1/4 and 3/4.
        for name, mean, largest, square in [("pressure", -.25, 2., 1.75),
                                            ("shear", 2.75, 4., 12.25),
                                            ("total", 2.5, 3., 7.)]:
            self.assertAlmostEqual(startup[name]["mean_n"], mean)
            self.assertAlmostEqual(startup[name]["max_abs_n"], largest)
            self.assertAlmostEqual(startup[name]["rms_n"], math.sqrt(square))
        self.assertEqual(run["split"]["hold"]["total"]["mean_n"], -2.5)
        first = run["split"]["first_hold"]
        self.assertEqual((first["start_s"], first["end_s"]), (.5, .75))
        self.assertEqual(first["total"], dict(mean_n=-2., max_abs_n=2., rms_n=2.))
        self.assertEqual(run["forced"]["startup"]["total"]["rms_n"], .5)
        self.assertEqual(run["forced"]["hold"]["total"]["rms_n"], 0.)

    def test_wrong_order_and_incompatible_controls(self):
        a, b, c, d = self.folders
        with self.assertRaisesRegex(ValueError, "split runs first"):
            self.study(c, d, a, b)
        with self.assertRaisesRegex(ValueError, "Missing fine endpoint"):
            self.study(b, a, d, c)
        model, times, sites, info = self.runs[c]
        for changed, error in [
            (((32, "strip-forced", *model[2:]), times, sites, info), "wall method"),
            ((model, times, sites, {"strip_depth_m": None}), "depth"),
            ((model, times, [(10, (0., .5, 1.))], info), "ownership"),
            ((model, clock(.25, .5, .75, 1.), sites, info), "clocks differ"),
        ]:
            self.runs[c] = changed
            with self.subTest(error=error), self.assertRaisesRegex(ValueError, error):
                self.study()

    def test_refinement_requires_a_complete_partition_without_interpolation(self):
        for times, error in [
            (FINE[:-1], "Missing fine endpoint"),
            (clock(.0625, .25, .5, .75, 1.), "Missing fine endpoint"),
            (COARSE, "multiple fine steps"),
            ([(.03125, .01), *FINE[1:]], "durations"),
            ([*FINE, (1.25, .25)], "extend beyond"),
        ]:
            with self.subTest(error=error), self.assertRaisesRegex(ValueError, error):
                substeps(COARSE, times)


if __name__ == "__main__":
    unittest.main()
