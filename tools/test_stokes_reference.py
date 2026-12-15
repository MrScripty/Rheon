"""Analytic invariants for the aligned-box sparse history and its CSV boundary."""

import contextlib
import csv
from dataclasses import replace
import io
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

try:
    import numpy as np
    import stokes_reference as ref
except ModuleNotFoundError as error:
    if error.name not in ("numpy", "scipy"):
        raise
    ref = None


def free_centres(d):
    """Remove blocked points from the face-centred lattice by physical bounds."""
    coordinates = [(np.arange(20) + 0.5) / 20] * 3
    coordinates[d] = np.arange(1, 20) / 20
    xyz = np.stack(np.meshgrid(*coordinates, indexing="ij"), axis=-1).reshape(-1, 3)
    return xyz[np.any((xyz < 0.4) | (xyz > 0.6), axis=1)]


def as_csv(records):
    stream = io.StringIO()
    output = csv.writer(stream)
    output.writerow(ref.HEADER)
    output.writerows(records)
    stream.seek(0)
    return stream


@unittest.skipIf(ref is None, "The Stokes comparison needs NumPy and SciPy")
class StokesTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.ops = ref.assemble()
        cls.faces = [free_centres(d) for d in range(3)]
        cls.records = [
            row for method in ref.METHODS for row in ref.history(cls.ops, method)
        ]

    def test_face_weights_and_acceleration(self):
        self.assertEqual(
            self.ops.jump.shape, (3 * (19 * 20**2 - 5 * 4**2), 20**3 - 4**3)
        )
        for d, xyz in enumerate(self.faces):
            axis = slice(d * len(xyz), (d + 1) * len(xyz))
            y, z = xyz[:, (d + 1) % 3], xyz[:, (d + 2) % 3]
            np.testing.assert_allclose(self.ops.drive[axis], y + 0.3 * z**2, rtol=1e-15)
            # A linear correction of (13 - 3j)/30 on links j=1..6
            # adds half a cell with first moment zero about the wall.
            on_ray = (abs(y - 0.5) < 0.1) & (abs(z - 0.5) < 0.1)
            distance = np.rint((abs(xyz[:, d] - 0.5) - 0.1) * 20)
            change = np.where(on_ray & (distance <= 6), (13 - 3 * distance) / 30, 0)
            np.testing.assert_allclose(self.ops.weights[axis], 1 + change, rtol=1e-15)

    def test_uniform_free_speed_has_only_wall_and_normal_strain(self):
        speeds = np.array([1.0, -2.0, 0.5])
        v = np.repeat(speeds, len(self.faces[0]))
        # Per component, count the two outer and two internal normal
        # planes, then the four tangent surfaces of each type.
        panels = 2 * 20**2 + 2 * 4**2 + 4 * 20 * 19 + 4 * 4**2
        friction = 2 * 0.002 / 20
        expected = friction * panels * (speeds @ speeds)
        self.assertAlmostEqual(v @ (self.ops.stiffness @ v), expected, places=13)
        np.testing.assert_allclose(
            self.ops.traction @ v, friction * 4 * 4**2 * speeds, rtol=2e-15
        )

    def test_symmetric_and_antisymmetric_velocity_gradients(self):
        x, y, z = self.faces
        zero = np.zeros(len(z))
        stretch = np.r_[x[:, 1], y[:, 0], zero]
        rotate = np.r_[x[:, 1], -y[:, 0], zero]
        # Only the mixed XY strain changes. At each complete edge
        # the squared symmetric derivative changes from zero to four.
        complete = 20 * 19**2 - 4 * 5**2
        expected = 4 * 0.002 / 20**3 * complete
        k = self.ops.stiffness
        actual = stretch @ (k @ stretch) - rotate @ (k @ rotate)
        self.assertAlmostEqual(actual, expected, places=13)

    def test_uniform_gravity_hydrostatic_pressure_across_four_steps(self):
        ops = replace(self.ops, drive=np.zeros_like(self.ops.drive))
        xyz = (np.indices((20, 20, 20)).reshape(3, -1).T + 0.5) / 20
        wet = xyz[np.any(abs(xyz - 0.5) > 0.1, axis=1)]
        pressure = (wet - 0.5) @ [1.1, -0.43, 0.61]
        for method in ref.METHODS:
            for row in ref.history(ops, method):
                self.assertAlmostEqual(
                    row[4], np.sqrt(np.mean(pressure**2)), delta=1e-12
                )
                self.assertLess(row[3], 1e-14)
                np.testing.assert_allclose(row[5:], 0, atol=1e-15)

    def test_reversing_drive_cancels_without_viscosity(self):
        inviscid = replace(
            self.ops, stiffness=self.ops.stiffness * 0, traction=self.ops.traction * 0
        )
        for method in ref.METHODS:
            a, b, c, d = ref.history(inviscid, method)
            self.assertGreater(a[2], 1e-4)
            self.assertAlmostEqual(b[2], (4 / 3) * a[2], delta=1e-15)
            self.assertAlmostEqual(c[2], a[2], delta=1e-15)
            self.assertLess(d[3], 1e-14)
            viscous = [row for row in self.records if row[0] == method]
            self.assertGreater(viscous[-1][3], 1e-6)
            self.assertTrue(all(row[-1] > 0 for row in viscous[1:]))

    def test_compare_requires_full_histories_and_finite_matching_metrics(self):
        ref.compare(as_csv(reversed(self.records)), self.records)
        with self.assertRaisesRegex(
            ValueError, r"^Missing Stokes results .*diagonal6.*4"
        ):
            ref.compare(as_csv(self.records[:-1]), self.records)
        with self.assertRaisesRegex(
            ValueError, r"^Unexpected or duplicate method and step at line 10$"
        ):
            ref.compare(as_csv([*self.records, self.records[0]]), self.records)
        for index, name in enumerate(ref.HEADER[2:], 2):
            for bad in ("nan", "inf", self.records[-1][index] + 1e-9):
                changed = list(self.records[-1])
                changed[index] = bad
                with self.assertRaisesRegex(
                    ValueError, f"^diagonal6 step 4 {name} expected "
                ):
                    ref.compare(as_csv([*self.records[:-1], changed]), self.records)

    def test_compare_refuses_invalid_csv_even_when_close(self):
        with self.assertRaisesRegex(ValueError, "^Invalid Stokes CSV header$"):
            ref.compare(io.StringIO("speed\n"), self.records)
        with self.assertRaisesRegex(ValueError, "^Line 2 has the wrong column count$"):
            ref.compare(as_csv([self.records[0][:-1]]), self.records)
        for value in ("", "bogus", " 0", "0_0"):
            changed = [*self.records[0][:-1], value]
            with self.assertRaisesRegex(
                ValueError, "^Malformed dissipation_w at line 2$"
            ):
                ref.compare(as_csv([changed, *self.records[1:]]), self.records)
        changed = [*self.records[0][:-1], -1e-20]
        with self.assertRaisesRegex(ValueError, "^mac step 1 dissipation_w expected "):
            ref.compare(as_csv([changed, *self.records[1:]]), self.records)

    def test_cli_refuses_second_bad_history_before_writing(self):
        with TemporaryDirectory() as folder:
            a, b = Path(folder) / "a.csv", Path(folder) / "b.csv"
            a.write_text(as_csv(self.records).getvalue())
            b.write_text(as_csv(self.records[:-1]).getvalue())
            out, err = io.StringIO(), io.StringIO()
            with (
                patch.object(
                    sys, "argv", ["stokes_reference.py", "--compare", str(a), str(b)]
                ),
                contextlib.redirect_stdout(out),
                contextlib.redirect_stderr(err),
                self.assertRaises(SystemExit) as error,
            ):
                ref.main()
            self.assertEqual(error.exception.code, 2)
            self.assertIn(
                f"{b} — Missing Stokes results [('diagonal6', '4')]", err.getvalue()
            )
            self.assertEqual(out.getvalue(), "")


if __name__ == "__main__":
    unittest.main()
