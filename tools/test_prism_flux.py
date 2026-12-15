"""Analytic aperture and velocity integrals for prism crossflow checks."""

import math
import unittest

try:
    import numpy as np

    from prism_flux import _sample, _segments, compare
except ModuleNotFoundError as error:
    if error.name != "numpy":
        raise
    np = None


class Square:
    def __init__(self, offset):
        self.x = np.array([0, 0.625 + offset, 0.875 + offset, 2])
        self.t = np.array([0, 0.375, 0.5])

    def velocity(self, x, y):
        if np.any((self.x[1] < x) & (x < self.x[2]) & (abs(y - 0.5) < 0.125)):
            raise AssertionError("Quadrature entered the square")
        return x + y**2, y - x**2


def square(offset_cells):
    """Integrate quadratic face means independently on a 64 by 32 grid."""
    n = 32
    j, i = np.indices((n, 2 * n))
    ax, ay = np.ones(i.shape), np.ones(i.shape)
    rows = slice(12, 21)
    ax[12:20, (21 if offset_cells else 20) : 29] = 0
    ay[rows, 20:28] = 0
    ay[rows, 20] = offset_cells
    ay[rows, 28] = 1 - offset_cells
    u = i / n + ((j + 0.5) ** 2 + 1 / 12) / n**2
    v = j / n - ((i + 0.5) ** 2 + 1 / 12) / n**2
    for col, start in [(20, 20), (28, 28 + offset_cells)]:
        width = ay[rows, col]
        v[rows, col] = (
            j[rows, col] / n - ((start + width / 2) ** 2 + width**2 / 12) / n**2
        )
    u[ax == 0] = v[ay == 0] = 1000
    return "square", n, offset_cells / n, Square(offset_cells / n), u, v, ax, ay


@unittest.skipIf(np is None, "requires NumPy")
class FluxTests(unittest.TestCase):
    def test_aligned_control_has_no_partial_apertures(self):
        r = compare(*square(0))
        self.assertEqual(r["partial_count"], 0)
        self.assertEqual(r["min_partial"], 0)
        self.assertEqual(r["partial_rms_m_s"], 0)
        self.assertEqual(r["near_count"], r["full_count"])
        self.assertGreater(r["y_corner_count"], 0)
        self.assertGreater(r["y_side_count"], 0)
        self.assertLess(r["near_peak_m_s"], 2e-15)

    def test_error_at_corner_and_on_side_has_different_flux_per_face(self):
        case = square(0.25)
        v = case[5]
        v[12, 28] -= 0.2
        v[16, 20] += 0.4
        r = compare(*case)
        self.assertEqual(r["partial_count"], 18)
        self.assertEqual(r["small_count"], 9)
        self.assertEqual(r["x_partial_count"], 0)
        self.assertEqual(r["y_partial_count"], 18)
        self.assertEqual(r["small_area_m2"], 9 * 0.25 / 32)
        self.assertEqual(r["partial_area_m2"], 9 / 32)
        self.assertAlmostEqual(r["y_corner_peak_m_s"], 0.2)
        self.assertAlmostEqual(r["y_side_peak_m_s"], 0.4)
        self.assertAlmostEqual(r["small_rms_m_s"], 0.4 / 3)
        self.assertAlmostEqual(r["partial_rms_m_s"], math.sqrt(0.2 / 18))
        self.assertAlmostEqual(
            r["partial_flux_abs_m3_s"], (0.2 * 0.75 + 0.4 * 0.25) / 32
        )
        self.assertAlmostEqual(
            r["partial_flux_rms_m3_s"], math.hypot(0.15, 0.1) / (32 * math.sqrt(18))
        )
        self.assertAlmostEqual(
            r["partial_pct"], 100 * math.sqrt(0.2 / 18) / r["partial_ref_rms_m_s"]
        )

    def test_small_opening_preserves_the_average_without_dividing_by_a_floor(self):
        r = compare(*square(2**-30))
        self.assertEqual(r["min_partial"], 2**-30)
        self.assertLess(r["small_peak_m_s"], 2e-15)

    def test_wet_segments_on_either_side_of_a_diamond_tip(self):
        # A half-cell shift puts the tip in the middle of a Y face at
        # (48, 21). The cut solid occupies its middle 2*(8√2−11) cells.
        n = 64
        center = 48.5 / n
        cell = (21, 48)
        a = _segments("diamond", n, center, 1)
        r = 8 * math.sqrt(2) - 11
        self.assertAlmostEqual(a[-1][cell], 1 - 2 * r)
        field = Square(0)
        field.x = np.array([0, center, 2])
        field.t = np.array([0, 0.7, 1])

        def velocity(x, y):
            self.assertTrue(np.all(abs(x * n - 48.5) >= r))
            return x, (x * n - 48.5) ** 2

        field.velocity = velocity
        mean = _sample(
            "diamond", n, center, field, 1, *(np.array([v[cell]]) for v in a)
        )
        self.assertAlmostEqual(mean[0], (0.5**3 - r**3) / (3 * (0.5 - r)), places=14)

    def test_shifted_diamond_section_flux_and_crossflow_symmetry(self):
        n = 32
        center = 0.75 - 0.25 / n
        ax, ay = (_segments("diamond", n, center, d)[-1] for d in (0, 1))
        # Integrating a constant velocity over an entire section must
        # give the duct width minus the analytical blocked chord.
        for aperture, axis, mid in ((ax, 0, center), (ay, 1, 0.5)):
            coord = np.arange(aperture.shape[1 - axis]) / n
            chord = np.maximum(0, math.sqrt(2) / 4 - 2 * abs(coord - mid))
            width = (1 if axis == 0 else 2) - chord
            np.testing.assert_allclose(
                aperture.sum(axis) / n, width, atol=1e-15, rtol=0
            )

        field = Square(0)
        field.x = np.array([0, center, 2])
        field.t = np.array([0, 0.3, 0.7, 1])

        def velocity(x, y):
            self.assertTrue(np.all(abs(x - center) + abs(y - 0.5) >= math.sqrt(2) / 8))
            return x, y - 0.5

        field.velocity = velocity
        y, x = np.indices(ax.shape) / n
        r = compare("diamond", n, center - 0.75, field, x, y - 0.5, ax, ay)
        self.assertGreater(r["x_partial_count"], 0)
        self.assertGreater(r["y_partial_count"], 0)
        self.assertLess(r["near_peak_m_s"], 1e-15)

    def test_element_crossing_on_a_sloping_diamond_strip(self):
        # Integrate (y/h(x) - t0)² on only the part above t0. The trace
        # crosses the element edge strictly inside a full Y face.
        field = Square(0)
        field.x = np.array([0, 0.75, 2])
        field.t = np.array([0, 0.7, 1])
        h0 = 0.5 - math.sqrt(2) / 8
        field.velocity = lambda x, y: (x, np.maximum(0, y / (h0 + x - 0.75) - 0.7) ** 2)
        a = _segments("diamond", 8, 0.75, 1)
        mean = _sample("diamond", 8, 0.75, field, 1, *(np.array([v[2, 6]]) for v in a))
        end = 0.25 / 0.7
        integral = (
            (1 / h0 - 1 / end) / 16 - 0.35 * math.log(end / h0) + 0.49 * (end - h0)
        )
        self.assertAlmostEqual(mean[0], 8 * integral, places=14)

    def test_invalid_shapes_nonfinite_values_and_aperture_mismatch(self):
        for change in ("grid", "speed", "fraction", "mismatch", "shift", "shape"):
            case = list(square(0.25))
            if change == "grid":
                case[4] = case[4].T
            elif change == "speed":
                case[5][0, 0] = math.nan
            elif change == "fraction":
                case[7][0, 0] = 1.1
            elif change == "mismatch":
                case[6][0, 0] = 0.2
            elif change == "shift":
                case[2] = math.nan
            else:
                case[0] = "rotated"
            with self.subTest(change=change), self.assertRaises(ValueError):
                compare(*case)
