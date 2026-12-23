"""Manufactured checks for decomposing errors on periodic pressure patches."""

from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import numpy as np

import prism_pressure as study


class Manufactured:
    window = "hold"
    bands_n = np.array([1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0])

    @staticmethod
    def inside(x, y):
        return x < 0.5

    @staticmethod
    def sample(x, y, extension="constant"):
        if x.ndim == 1:
            return np.full_like(x, 2.0)
        return np.where(x < 0.5, 1.0 if extension == "constant" else 3.0, 2.0)


def stencil(driver, run, pressure):
    # A tiny linear stencil deliberately crosses an interior sample.
    a, b = pressure[0]
    rows = np.zeros((8, 19))
    rows[0, 4] = -0.25
    rows[0, 7:11] = [a, a + 2 * b, 3 * b, a - b]
    rows[:, 11:] = np.eye(8)
    return rows


class Tests(unittest.TestCase):
    def test_exterior_influence_includes_slopes_on_adjacent_patches(self):
        data = dict(
            i=np.array([[0, 1]]),
            j=np.array([[0, 0]]),
            wet=np.ones((1, 2)),
            hold_pa=np.array([[4.0, 5.0]]),
        )
        history = [
            dict(
                pressure_n=14,
                applied_pressure_n=-1,
                **{f"p{i}_n": 14 if i == 0 else 0 for i in range(8)},
            )
        ]
        with patch.object(study, "_probe", stencil):
            result = study._forces(None, dict(n=2), Manufactured(), data, history)
            self.assertEqual(result["solid_centres"], 1)
            linear = result["forces"]["linear"]
            self.assertEqual(linear["quadrature"]["total_n"], -0.5)
            self.assertEqual(linear["sampling"]["total_n"], 4.5)
            self.assertEqual(linear["exterior_field"]["total_n"], 6.0)
            self.assertEqual(linear["interior_extension"]["total_n"], 3.0)
            self.assertEqual(linear["mirror"]["total_n"], 7.0)
            for method in result["forces"].values():
                contributions = [
                    method[key]["bands_n"]
                    for key in (
                        "quadrature",
                        "sampling",
                        "exterior_field",
                        "interior_extension",
                    )
                ]
                np.testing.assert_allclose(
                    np.sum(contributions, axis=0), method["net"]["bands_n"]
                )
            for k in ["p0_n", "pressure_n", "applied_pressure_n"]:
                with self.assertRaises(ValueError):
                    study._forces(
                        None,
                        dict(n=2),
                        Manufactured(),
                        data,
                        [dict(history[0], **{k: 0})],
                    )

    def test_read_requires_complete_ordered_finite_samples_and_balanced_flux(self):
        run = dict(shape="square", n=8, steps=4, shift_x_cells=0, min_wet_fraction=1.0)
        rows = [
            "square,8,0,4,%d,%d,%d,1,1,1,0.125,0,2,0.25,0"
            % (i, j, int(i not in (5, 6) or j not in (3, 4)))
            for j in range(8)
            for i in range(16)
        ]
        with TemporaryDirectory() as temp:
            path = Path(temp) / "fields.csv"

            def read(data):
                path.write_text(study._FIELDS + "\n" + "\n".join(data) + "\n")
                return study._read(path, [run])

            self.assertEqual(read(rows)["hold_pa"].shape, (8, 16))
            for invalid in [rows[1:], rows + [rows[0]], rows[::-1]]:
                with self.assertRaises(ValueError):
                    read(invalid)
            for i, value in [
                (0, "diamond"),
                (2, "0.25"),
                (3, "6"),
                (6, "0.9"),
                (7, "1.1"),
                (9, "nan"),
                (10, "0.2"),
                (14, "0.5"),
            ]:
                parts = rows[23].split(",")
                parts[i] = value
                with self.subTest(i=i), self.assertRaises(ValueError):
                    read(rows[:23] + [",".join(parts)] + rows[24:])


if __name__ == "__main__":
    unittest.main()
