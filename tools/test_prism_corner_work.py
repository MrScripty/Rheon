"""Check force signs, positive work and patch ownership at a 45° turn."""

import math
import unittest

try:
    import numpy as np

    from prism_corner_work import compare
    from test_prism_corner_flux import example
except ModuleNotFoundError as exc:
    if exc.name != "numpy":
        raise
    np = None


def fixture(n=32, shift=0.0, shape="diamond"):
    args = example(n, shift, shape)
    j, i = np.indices((n, 2 * n))
    x, y = i - 0.75 * n - shift, abs(j + 0.5 - n / 2) - 0.5
    if shape == "diamond":
        # Fold a column at the tip and integrate the clipped height on
        # each side. This calculation uses no aperture or panel data.
        def integral(x):
            a = np.maximum(0, math.sqrt(2) * n / 8 - y - abs(x))
            return np.sign(x) * np.where(a >= 1, a - 0.5, a**2 / 2)

        def covered(start, stop):
            depth = math.sqrt(2) * n / 8 - y
            cap = np.where(depth >= 1, depth - 0.5, np.maximum(0, depth) ** 2 / 2)
            return (
                integral(start)
                - integral(stop)
                + (np.sign(stop) - np.sign(start)) * cap
            )

        wet = 1 - covered(x, x + 1)
    else:
        width = np.clip(np.minimum(x + 1, n / 8) - np.maximum(x, -n / 8), 0, 1)
        wet = 1 - width * (y < n / 8)
    return args + [np.clip(wet, 0, 1)]


@unittest.skipIf(np is None, "requires NumPy")
class CornerWorkTests(unittest.TestCase):
    def test_triangle_force_at_either_fixed_end_and_transpose_work(self):
        for i, j in ((26, 18), (21, 13)):
            case = fixture()
            u, v = case[4:6]
            u.fill(0)
            v.fill(0)
            u[j, i + int(i > 24)] = 3.0
            v[j + int(j > 16), i] = -1.0
            row = compare(*case)["triangle_all"]
            # Wet legs have length (6 - 4√2) h and k_wall = 4μ.
            g = 0.01 * (6 - 4 * math.sqrt(2)) ** 2
            self.assertEqual(row["count"], 20)
            self.assertAlmostEqual(row["normal_x_n"], 3 * g)
            self.assertAlmostEqual(row["normal_y_n"], -g)
            self.assertAlmostEqual(row["normal_proxy_w"], 10 * g)
            self.assertAlmostEqual(row["shear_x_n"], 0.08)
            self.assertAlmostEqual(row["shear_y_n"], -0.08)
            self.assertAlmostEqual(row["shear_proxy_w"], 0.32)
            for op in ("normal", "shear"):
                self.assertAlmostEqual(
                    row[op + "_proxy_w"],
                    3 * row[op + "_x_n"] - row[op + "_y_n"],
                )

    def test_tip_face_samples_two_strains_with_distinct_normals(self):
        case = fixture()
        u, v = case[4:6]
        u.fill(0)
        v.fill(0)
        u[21, 24] = 1
        rows = compare(*case)
        row = rows["corner_outer2"]
        self.assertEqual(row["count"], 4)
        cut = 4 * math.sqrt(2) - 5
        self.assertAlmostEqual(row["area_m2"], 4 * math.sqrt(2) * cut / 32)
        self.assertAlmostEqual(row["normal_proxy_w"], 0)
        self.assertAlmostEqual(row["shear_proxy_w"], 0.04 * cut / (1 - cut))
        self.assertAlmostEqual(row["shear_x_n"], row["shear_proxy_w"])
        self.assertAlmostEqual(row["shear_y_n"], 0)
        self.assertEqual(rows["triangle_all"]["shear_proxy_w"], 0)
        self.assertEqual(rows["corner_rest2"]["shear_proxy_w"], 0)

    def test_two_cell_and_fixed_disks_clip_partial_strains(self):
        rows = compare(*fixture(64))
        # In projected cell widths each wet patch spans [k+f,k+1].
        # The two radii end in the second and third patches respectively.
        f = 8 * math.sqrt(2) - 11
        for k, name in ((1, "triangle_outer2"), (2, "triangle_outer16")):
            width = k * math.sqrt(2) - (k + 1) * f
            self.assertEqual(rows[name]["count"], 4 * (k + 1))
            self.assertAlmostEqual(rows[name]["area_m2"], 4 * math.sqrt(2) * width / 64)
            # One metre of span, constant imposed X and Y velocity.
            cells = 4 * width / (1 - f)
            self.assertAlmostEqual(
                rows[name]["normal_x_n"], cells * 0.01 * (1 - f) ** 2 / 8
            )

    def test_fitted_means_and_clipped_disks_at_shifted_positions(self):
        for shift in (-0.25, 0.0, 0.25):
            rows = compare(*fixture(64, shift))
            self.assertGreater(
                rows["triangle_outer16"]["area_m2"], rows["triangle_outer2"]["area_m2"]
            )
            for kind in ("triangle", "corner"):
                record = rows[kind + "_all"]
                for key, value in record.items():
                    if key == "count":
                        continue
                    if not key.startswith("ref_") and key != "area_m2":
                        self.assertAlmostEqual(value, record["ref_" + key])
                    for suffix in ("2", "16"):
                        self.assertAlmostEqual(
                            value,
                            rows[kind + "_outer" + suffix][key]
                            + rows[kind + "_rest" + suffix][key],
                        )

    def test_empty_square_and_corrupt_geometry(self):
        rows = compare(*fixture(shape="square"))
        self.assertTrue(all(not any(row.values()) for row in rows.values()))
        for index in (6, 7, -1):
            case = fixture()
            case[index][18, 26] += 0.02
            with self.assertRaises(ValueError):
                compare(*case)
        case = fixture()
        case[4][0, 0] = np.nan
        with self.assertRaises(ValueError):
            compare(*case)
