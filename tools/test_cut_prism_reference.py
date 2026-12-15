"""Cross-check the band loads with the original fitted rectangular solver."""

import unittest

import numpy as np
import cut_prism_reference as study
import prism_reference as old


class BandReferenceTests(unittest.TestCase):
    def test_exact_pressure_and_tangential_slope_on_clipped_bands(self):
        shift = -1 / 128
        square = study.Square(*old.mesh(3, 2.6, shift), shift_x=shift)
        x, y = square.velocity_xy.T
        # X force from pressure 2−x, shear from u=y², v=2x.
        bins = square.wall_bins(np.r_[y**2, 2 * x], 2 - square.pressure_xy[:, 0])
        np.testing.assert_allclose(
            bins[:4, 0],
            [(2 - 0.625 - shift) / 16] * 2 + [-(2 - 0.875 - shift) / 16] * 2,
            rtol=0,
            atol=2e-14,
        )
        np.testing.assert_allclose(
            bins[4:, 1], -0.01 * (0.75 + 2) / 16, rtol=0, atol=2e-14
        )
        np.testing.assert_array_equal(bins[:4, 1], 0.0)
        np.testing.assert_array_equal(bins[4:, 0], 0.0)

    def test_aligned_reference_unchanged_with_bands(self):
        original = old.reference(4, 16, grading=3.0, shift_m=1 / 128)
        cut = study.reference("square", 4, 16, shift_m=1 / 128)
        for a, b in zip(original, cut, strict=True):
            self.assertEqual({k: b[k] for k in a}, a)

    def test_translated_diamond_bands_sum_to_direct_loads(self):
        for row in study.reference("diamond", 4, 16, shift_m=-1 / 128):
            for prefix, total in (("p", "pressure_n"), ("s", "shear_n")):
                self.assertAlmostEqual(
                    sum(row[f"{prefix}{i}_n"] for i in range(8)), row[total], places=13
                )

    def test_reject_invalid_shape_and_clock(self):
        for case in (("wrong", 4, 16), ("diamond", 3, 3), ("square", 3, 9000)):
            with self.assertRaises(ValueError):
                study.reference(*case)


if __name__ == "__main__":
    unittest.main()
