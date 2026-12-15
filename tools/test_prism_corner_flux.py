"""Manufactured face errors and exact straight-line clips at prism tips."""

import math
import unittest

try:
    import numpy as np

    import prism_flux
    from prism_corner_flux import compare
except ModuleNotFoundError as exc:
    if exc.name != "numpy":
        raise
    np = None


class Constant:
    def __init__(self, center, diamond):
        self.x = np.array([0, center, 2])
        self.t = np.array([0, 1 if diamond else 0.5])

    def velocity(self, x, y):
        return np.full_like(x, 0.125), np.full_like(y, -0.0625)


def example(n=32, shift=0.0, shape="diamond"):
    """Split each side at integer crossings and integrate its oriented area."""
    center = 0.75 + shift / n
    if shape == "diamond":
        base = np.array([[0, -1], [1, 0], [0, 1], [-1, 0]]) * (math.sqrt(2) / 8)
    else:
        base = np.array([[-1, -1], [1, -1], [1, 1], [-1, 1]]) / 8
    vertices = (base + [center, 0.5]) * n
    rows = []
    for start, stop in zip(vertices, np.roll(vertices, -1, axis=0), strict=True):
        times = [0, 1]
        for a, b in zip(start, stop, strict=True):
            lo, hi = sorted((a, b))
            for plane in range(math.floor(lo) + 1, math.ceil(hi)):
                times.append((plane - a) / (b - a))
        times.sort()
        delta = stop - start
        for lo, hi in zip(times[:-1], times[1:], strict=True):
            xy = start + delta * ((hi + lo) / 2)
            area = np.array([delta[1], -delta[0]]) * ((hi - lo) / n)
            cell = np.floor(xy) - ((area < 0) & (xy % 1 == 0))
            rows.append([*cell, *(xy / n), *area] + [0] * 13)
    field = Constant(center, shape == "diamond")
    ax, ay = (prism_flux._segments(shape, n, center, axis)[-1] for axis in (0, 1))
    u, v = field.velocity(ax, ay)
    return [shape, n, shift / n, field, u, v, ax, ay, np.array(rows)]


@unittest.skipIf(np is None, "requires NumPy")
class CornerTests(unittest.TestCase):
    def test_shared_aperture_between_distinct_sides(self):
        case = example()
        case[4][10, 24] = -0.25
        case[5][20, 22] = 0.25
        rows = compare(*case)
        self.assertEqual(rows["x_turn"]["count"], 2)
        self.assertEqual(rows["x_triangle"]["count"], 20)
        self.assertEqual(rows["x_multi"]["count"], 0)
        self.assertEqual(rows["x_multi"]["i"], -1)
        row = rows["x_turn"]
        opening = 6 - 4 * math.sqrt(2)
        self.assertEqual((row["i"], row["j"]), (24, 10))
        self.assertAlmostEqual(row["fraction"], opening)
        self.assertAlmostEqual(row["x_m"], 0.75)
        self.assertAlmostEqual(row["y_m"], (10 + opening / 2) / 32)
        self.assertEqual(row["measured_m_s"], -0.25)
        self.assertAlmostEqual(row["reference_m_s"], 0.125)
        self.assertAlmostEqual(row["rms_m_s"], 0.375 / math.sqrt(2))
        self.assertAlmostEqual(row["flux_at_peak_m3_s"], -0.375 * opening / 32)
        self.assertAlmostEqual(row["flux_abs_m3_s"], 0.375 * opening / 32)
        self.assertAlmostEqual(rows["y_triangle"]["peak_m_s"], 0.3125)
        self.assertLess(rows["y_turn"]["peak_m_s"], 1e-15)

    def test_shift_moves_corner_inside_a_cell_and_preserves_face_partition(self):
        case = example(32, -0.25)
        case[4][10, 24] = 0.5
        rows = compare(*case)
        self.assertEqual(rows["x_turn"]["count"], 0)
        self.assertEqual(rows["x_multi"]["count"], 2)
        self.assertGreater(rows["x_multi_all"]["count"], 2)
        self.assertAlmostEqual(rows["x_multi"]["peak_m_s"], 0.375)
        control = prism_flux.compare(*case[:-1])
        for axis in "xy":
            parts = [
                rows[f"{axis}_{key}"] for key in ("turn", "multi", "triangle", "other")
            ]
            for key in ("count", "flux_abs_m3_s", "area_m2"):
                self.assertAlmostEqual(
                    sum(p[key] for p in parts), control[f"{axis}_partial_{key}"]
                )
            self.assertEqual(
                rows[f"{axis}_near"]["count"], control[f"{axis}_near_count"]
            )

    def test_physical_disk_extends_beyond_the_two_cell_strip(self):
        case = example(64)
        case[4][46, 48] += 0.25
        case[4][39, 54] -= 0.125
        rows = compare(*case)
        self.assertLess(rows["x_outer2"]["peak_m_s"], 1e-15)
        self.assertAlmostEqual(rows["x_outer16"]["peak_m_s"], 0.25)
        self.assertLess(rows["x_outer16_near"]["peak_m_s"], 1e-15)
        self.assertAlmostEqual(rows["x_rest16"]["peak_m_s"], 0.125)
        self.assertAlmostEqual(rows["x_rest16"]["flux_abs_m3_s"], 0.125 / 64)
        for axis in "xy":
            for local, rest in (("outer2", "rest2"), ("outer16_near", "rest16")):
                self.assertEqual(
                    rows[f"{axis}_{local}"]["count"] + rows[f"{axis}_{rest}"]["count"],
                    rows[f"{axis}_near"]["count"],
                )

    def test_aligned_square_has_no_partial_faces(self):
        rows = compare(*example(shape="square"))
        for axis in "xy":
            self.assertEqual(rows[f"{axis}_partial"]["count"], 0)
            self.assertGreater(rows[f"{axis}_outer2"]["count"], 0)
            self.assertLess(rows[f"{axis}_outer2"]["peak_m_s"], 1e-15)

    def test_reject_malformed_or_misplaced_patch_geometry(self):
        case = example()
        p = case[-1]
        bad = p.copy()
        bad[0, 4:6] *= -1
        for patches in (bad, p[:, :-1], p[1:], example(32, 0.25)[-1]):
            with self.assertRaises(ValueError):
                compare(*case[:-1], patches)
