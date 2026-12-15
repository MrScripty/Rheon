"""Geometric checks against a differently tiled L and its perimeter."""

import math
import unittest

from bracket_edge_regions import REGIONS, area, fractions
from test_bracket_patches import geometry


def _cell(n, i, j, k):
    return i + n * (j + n * k)


class BracketRegionTests(unittest.TestCase):
    def test_entire_surface_is_covered_at_fixed_physical_width(self):
        # The independent fixture splits the caps along X. Merge both pieces
        # before splitting a single cell's area among the four regions.
        for n, w in (
            (8, 1 / 32),
            (16, 0.105),
            (32, 1 / 32),
            (100, 0.05),
            (132, 1 / 32),
        ):
            with self.subTest(n=n, width=w):
                groups = {}
                for axis, offset, cell, _, vector in geometry(n, (0, 0, 0)):
                    sign = "−" if offset < 0 else "+"
                    face = f"{sign}{'XYZ'[axis]} {abs(offset):.2f}"
                    key = cell, face
                    groups[key] = groups.get(key, 0.0) + abs(vector[axis])

                totals = {key: [] for key in REGIONS}
                for (cell, face), expected in groups.items():
                    self.assertAlmostEqual(area(n, cell, face), expected, places=15)
                    parts = fractions(n, cell, face, w)
                    self.assertEqual(tuple(parts), REGIONS)
                    self.assertAlmostEqual(math.fsum(parts.values()), 1.0, places=14)
                    for key, value in parts.items():
                        self.assertTrue(0 <= value <= 1)
                        totals[key].append(expected * value)

                # Six rectangular sides and two inset L caps. Each of the
                # 17 convex edges has two strips shortened at both ends.
                perimeter = 4 * 0.58
                interior = (perimeter - 12 * w) * (0.44 - 2 * w)
                interior += 2 * ((0.58 - 2 * w) ** 2 - 0.37**2)
                convex = 2 * w * (2 * perimeter + 5 * 0.44 - 34 * w)
                reference = {
                    "interior": interior,
                    "convex_edge": convex,
                    "reentrant_edge": 2 * 0.44 * w + 6 * w**2,
                    "convex_vertex": 10 * 3 * w**2,
                }
                for key, value in reference.items():
                    self.assertAlmostEqual(math.fsum(totals[key]), value, places=13)

    def test_cap_notch_and_both_endpoints(self):
        # At 8/m the notch splits one square in the cap into an L.
        # Three quarter squares round the notch lie in the reentrant band.
        for k, cap in ((2, "−Z 0.28"), (5, "+Z 0.72")):
            cell = _cell(8, 3, 3, k)
            expected = 0.125**2 - 0.08**2
            self.assertAlmostEqual(area(8, cell, cap), expected)
            parts = fractions(8, cell, cap)
            self.assertAlmostEqual(parts["reentrant_edge"], 3 / 32**2 / expected)
            self.assertEqual(parts["convex_vertex"], 0)
            for face in ("+X 0.42", "+Y 0.42"):
                parts = fractions(8, cell, face)
                self.assertAlmostEqual(parts["reentrant_edge"], 1 / 32 / 0.08)
                self.assertEqual(parts["convex_vertex"], 0)

    def test_cap_seam_interior_and_grid_plane_ownership(self):
        for i, j in ((30, 41), (30, 42), (41, 30), (42, 30)):
            parts = fractions(100, _cell(100, i, j, 72), "+Z 0.72")
            self.assertEqual(parts["interior"], 1)
        for i, sign, face in ((20, -1, "−X 0.21"), (42, 1, "+X 0.42")):
            self.assertAlmostEqual(area(100, _cell(100, i, 50, 50), face), 1e-4)
            with self.assertRaisesRegex(ValueError, "wrong side"):
                area(100, _cell(100, i - sign, 50, 50), face)

    def test_partial_convex_vertex_and_edge(self):
        # At 16/m the low X, Y corner lies 40 mm from each high cell face.
        parts = fractions(16, _cell(16, 3, 3, 4), "−Z 0.28")
        share = (1 / 32) / 0.04
        self.assertAlmostEqual(parts["convex_vertex"], share**2)
        self.assertAlmostEqual(parts["convex_edge"], 2 * share * (1 - share))
        self.assertAlmostEqual(parts["interior"], (1 - share) ** 2)
        self.assertEqual(parts["reentrant_edge"], 0)

    def test_invalid_grid_face_cell_and_width(self):
        n, face, cell = 8, "+Z 0.72", _cell(8, 3, 3, 5)
        self.assertGreater(area(n, cell, face), 0)
        for function in (area, fractions):
            for size, bad in ((7, cell), (257, cell), (n, -1), (n, n**3)):
                with self.assertRaisesRegex(ValueError, "grid size or cell"):
                    function(size, bad, face)
            with self.assertRaisesRegex(ValueError, "integer"):
                function(n, float(cell), face)
            with self.assertRaisesRegex(ValueError, "Unknown bracket face"):
                function(n, cell, "Z")
            with self.assertRaisesRegex(ValueError, "misses"):
                function(n, _cell(n, 4, 4, 5), face)
        for width in (0, 1e-99, -0.01, 0.106, math.inf, math.nan, None):
            with self.assertRaisesRegex(ValueError, "band width"):
                fractions(n, cell, face, width)
