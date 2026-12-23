"""Independent face and cell checks for the pressure jump loop criterion."""

import unittest

import numpy as np

import bracket_mass_loops as loops


class WetMassLoopTests(unittest.TestCase):
    def test_grid_aligned_cube_counts_and_corner_witness(self):
        # Solid is exactly 21 * (58 + 37) * 44 grid cubes. Lower corner
        # (21,21,28). The first Y row incident on the west wall carries
        # 1.5 x the previous row's X mass on its last interior link.
        wet = loops.bracket(100, 0)
        self.assertEqual(np.count_nonzero(wet == 0), 21 * 95 * 44)
        self.assertEqual(np.count_nonzero(wet == 1), 100**3 - 21 * 95 * 44)
        self.assertEqual(wet[42, 42, 28], 1.0)
        self.assertEqual(wet[41, 42, 28], 0.0)
        x = loops.bracket(100, 0, 0)
        self.assertEqual(x[20, 20, 28], 1.0)
        self.assertEqual(x[20, 21, 28], 0.0)
        a, _ = loops.links(wet, x, 0)
        self.assertEqual(a[19, 20, 28], 1.0)
        self.assertEqual(a[19, 21, 28], 1.5)
        self.assertEqual(a[20, 21, 28], 0.0)
        row = next(loops.measure(100, 0))
        self.assertEqual((row["x"], row["y"], row["z"]), (19, 20, 28))
        self.assertEqual(row["peak_bound"], 1 / 9)

    def test_partial_cell_and_apertures_at_inner_corner(self):
        # At 64/m the two arms end at 26.88. The bottom of the
        # extrusion is at 17.92. The open Z face is a 0.12 square.
        cell = (26, 26, 17)
        self.assertAlmostEqual(loops.bracket(64, 0)[cell], 0.92 + 0.08 * 0.12**2)
        self.assertAlmostEqual(loops.bracket(64, 0, 2)[cell], 0.12**2)
        self.assertAlmostEqual(loops.bracket(64, 0.25, 2)[cell], 0.0)
        rows = list(loops.measure(64, 0))
        witness = max(rows, key=lambda r: r["peak_bound"])
        self.assertGreater(witness["peak_bound"], 0.7)
        low, high, left, right = (witness[k] for k in ("low", "high", "left", "right"))
        self.assertAlmostEqual(
            abs(low - high), witness["peak_bound"] * (low + high + left + right)
        )

    def test_planar_wall_can_use_shifted_pressure_points(self):
        # Block y cells 3 and 4. Adjacent end cells retain 1/4
        # and 3/4 of their width. No mass travels past a closed face.
        y = np.array([1, 1, 0.25, 0, 0, 0.75, 1, 1])
        wet = np.broadcast_to(y[None, :, None], (4, 8, 5))
        areas = [
            wet[:-1],
            np.broadcast_to(np.array([1, 1, 0, 0, 0, 1, 1])[None, :, None], (4, 7, 5)),
            wet[:, :, :-1],
        ]
        lengths = []
        for axis, area in enumerate(areas):
            length, moved = loops.links(wet, area, axis)
            self.assertEqual(moved, 10.0 if axis == 1 else 0.0)
            lengths.append(length)
        np.testing.assert_array_equal(lengths[1][0, :, 0], [1, 0.75, 0, 0, 0, 1.25, 1])
        for a, b in ((0, 1), (1, 0), (1, 2), (2, 1)):
            row = loops.circulation(lengths, a, b)
            self.assertGreater(row["loops"], 0)
            self.assertEqual(row["incompatible"], 0)
            self.assertEqual(row["peak_bound"], 0.0)

    def test_no_spurious_loops_through_solid_or_isolated_mass(self):
        lengths = [np.ones((1, 2, 1)), np.ones((2, 1, 1))]
        lengths[0][0, 1, 0] = 4.0
        self.assertEqual(loops.circulation(lengths, 0, 1)["peak_bound"], 3 / 7)
        lengths[1][1, 0, 0] = 0.0
        self.assertEqual(loops.circulation(lengths, 0, 1)["loops"], 0)
        with self.assertRaises(ValueError):
            loops.links(np.ones((3, 1, 1)), np.zeros((2, 1, 1)), 0)

    def test_all_shifted_axes_close_active_mass(self):
        for shift in loops.SHIFTS:
            rows = list(loops.measure(32, shift))
            self.assertEqual(len(rows), 6)
            for r in rows:
                self.assertGreater(r["incompatible"], 0)
                self.assertGreater(r["moved_m3"], 0.0)
                self.assertTrue(0 < r["peak_bound"] < 1.0)
