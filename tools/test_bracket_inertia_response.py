"""Integrated bounds and validity checks for prescribed wall accelerations."""

import csv
from importlib.util import find_spec
from pathlib import Path
import tempfile
import unittest

import bracket_inertia_wall_audit as wall
from bracket_inertia_audit import refinement


class ResponseTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.file = Path(temp.name) / "wall.csv"
        self.ref = []
        self.probes = []
        for axis, h in wall.CASES:
            v = wall.AREA[axis] * h
            self.ref.append(
                [4, 2, 4, 500, axis, h, v, 0.00075, 0.00125, 0.00025, 0.001]
            )
            self.probes.append(
                ["cpu-mg", 64, axis, h, v, 0.002, 0.001, 0.0015, 0.0012, 1.0e-11, 15]
            )

    def read(self, rows, ref=False):
        with self.file.open("w", newline="") as stream:
            writer = csv.writer(stream)
            writer.writerow(wall.DUAL if ref else wall.WALL)
            writer.writerows(rows)
        return (wall.reference if ref else wall.projections)(self.file)

    def test_comparisons_use_the_same_true_force_on_both_grids(self):
        self.assertEqual(refinement(5.0, 5.01, (2.0, 4.0)), "worse")
        self.assertEqual(refinement(5.0, 4.99, (2.0, 4.0)), "improved")
        self.assertEqual(refinement(2.0, 4.0, (2.0, 4.0)), "unresolved")
        self.assertEqual(refinement(5.0, 5.0, (2.0, 4.0)), "unchanged")
        ref = self.read(self.ref, True)
        trial = self.read(self.probes)
        with self.assertRaises(ValueError):
            wall.analyse(ref, trial, trial)
        other = self.read([[r[0], 128, *r[2:5], 0.001, *r[6:]] for r in self.probes])
        result = wall.analyse(ref, trial, other)
        self.assertEqual(len(result), 6)
        for item in result:
            self.assertEqual(item["change"]["applied"], "improved")
            self.assertEqual(item["errors"]["cell"]["min_abs_pct"], 0.0)
            self.assertAlmostEqual(item["errors"]["applied"]["low_pct"], 60.0)

    def test_incomplete_or_inconsistent_wall_sets_are_rejected(self):
        for is_ref, rows, index in ((True, self.ref, 9), (False, self.probes, 4)):
            altered = rows[0].copy()
            altered[index] *= 2
            for bad in (rows[:-1], rows + [rows[0]], [altered, *rows[1:]]):
                with self.assertRaises(ValueError):
                    self.read(bad, is_ref)


@unittest.skipUnless(find_spec("scipy") and find_spec("numpy"), "needs SciPy")
class ComplementaryChecks(unittest.TestCase):
    def test_empty_duct_with_nonzero_dual_inlet_trace(self):
        import numpy as np
        from bracket_inertia_response import Moments, _correct

        grid = (
            np.array([0, 0.15, 0.4, 0.67, 1]),
            np.array([0, 0.2, 0.75, 1]),
            np.array([0, 0.2, 0.5]),
        )
        fluid = np.ones((4, 3, 2), bool)
        mask = np.zeros_like(fluid)
        mask[1:3, 1:, 1] = True
        volume = (0.67 - 0.15) * 0.8 * 0.6
        r = np.broadcast_to(0.2 * (grid[0] - 1)[:, None, None], (5, 4, 3))
        t = (np.zeros((5, 3, 2)), np.zeros((4, 4, 2)), np.zeros((4, 3, 3)))
        # U = +X. Both pressure responses on the absent part vanish.
        moments = Moments(grid, grid)
        moments.add(0, (0, 0, 0), np.ones(fluid.shape))
        for d in (0, 1):
            c, s, v = _correct(
                grid, fluid, d, mask, (r if d == 0 else r * 0, t), moments
            )
            self.assertAlmostEqual(c, 0.0)
            self.assertAlmostEqual(v, volume)
            self.assertAlmostEqual(
                s, volume + (0.2**2 - 0.4 * volume if d == 0 else 0.0)
            )
        with self.assertRaises(ArithmeticError):
            _correct(grid, fluid, 0, mask, (r + 1, t), moments)

    @unittest.skipUnless(find_spec("pyamg"), "needs PyAMG")
    def test_dual_bounds_intersect_the_direct_bounds_and_reduce_width(self):
        from bracket_inertia_response import responses
        from bracket_inertia_bands import reference

        for a, b in zip(responses(5, 1), reference(5), strict=True):
            self.assertEqual((a["normal"], a["depth_m"]), (b["normal"], b["depth_m"]))
            self.assertLess(a["lower_n"], b["upper_n"])
            self.assertLess(b["lower_n"], a["upper_n"])
            self.assertLess(a["upper_n"] - a["lower_n"], b["upper_n"] - b["lower_n"])


if __name__ == "__main__":
    unittest.main()
