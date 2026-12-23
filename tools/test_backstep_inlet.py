"""Analytic controls for point sampling, slab integrals and inlet estimates."""

from contextlib import redirect_stdout
import csv
import io
import math
from pathlib import Path
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import backstep_inlet as step


def point(y=3.0, u=2.0, v=-0.5, uu=0.12, vv=0.04):
    return SimpleNamespace(y=y, u=u, v=v, uu=uu, vv=vv)


def measured(*points):
    # Only the upstream mean velocities and two normal stresses are available.
    return SimpleNamespace(profiles={-4: points})


class InletTests(unittest.TestCase):
    def test_single_peak_and_both_wall_gaps(self):
        rows = step.inlet(measured(point()), 1, 0.2)
        # Triangle through (1,0), (3,2), (9,0) with k at the peak = 0.12.
        self.assertAlmostEqual(rows[0].u, 0.5)
        self.assertAlmostEqual(rows[0].k, 0.03)
        self.assertAlmostEqual(rows[0].omega, math.sqrt(2.5))
        self.assertAlmostEqual(rows[0].v_high, -0.25)
        self.assertAlmostEqual(rows[1].v_high, -0.5)
        self.assertAlmostEqual(rows[-1].u, 1 / 6)
        self.assertAlmostEqual(rows[-1].k, 0.01)
        self.assertEqual(rows[-1].v_high, 0.0)

    def test_multiple_interior_knots_in_one_slab(self):
        ref = measured(
            point(1.25, 1, 0.0, 0.01, 0.03),
            point(1.75, 3, 0.3, 0.06, 0.10),
            point(2.00, 1, 0.1, 0.06, 0.02),
        )
        first = step.inlet(ref, 1, 1.0)[0]
        self.assertAlmostEqual(first.u, 0.125 + 1 + 0.5)
        self.assertAlmostEqual(first.k, 0.00375 + 0.0375 + 0.0225)
        self.assertEqual(first.v_high, 0.1)

    def test_every_resolution_conserves_integrals_and_length_only_scales_omega(self):
        # Moving the apex off grid does not change the area of a triangle.
        ref = measured(point(y=2.17))
        for n in range(1, 29):
            small = step.inlet(ref, n, 0.05)
            large = step.inlet(ref, n, 0.1)
            self.assertEqual([r.j for r in small], list(range(n, 9 * n)))
            self.assertTrue(all(r.n == n for r in small))
            self.assertEqual(small[-1].v_high, 0.0)
            self.assertAlmostEqual(math.fsum(r.u for r in small) / n, 8)
            self.assertAlmostEqual(math.fsum(r.k for r in small) / n, 0.48)
            for a, b in zip(small, large, strict=True):
                self.assertEqual(a[:-1], b[:-1])
                self.assertAlmostEqual(a.omega, 2 * b.omega)

    def test_layered_control_and_exponential_grid_preserve_inlet_integrals(self):
        ref = measured(point(y=2.17))
        for n in (2, 3, 4, 8, 28):
            uniform = step.inlet(ref, n, 0.1)
            baseline = step.graded_inlet(ref, n, 0.1, 0)
            self.assertEqual([r[3:] for r in baseline[n:]], [r[2:] for r in uniform])
            for grading in (1e-10, 2, 4, 8):
                rows = step.graded_inlet(ref, n, 0.1, grading)
                self.assertEqual(len(rows), 9 * n)
                self.assertEqual((rows[0][1], rows[n][1], rows[-1][2]), (0, 1, 9))
                self.assertTrue(all(r[3:] == (0, 0, 1e-6, 10) for r in rows[:n]))
                self.assertTrue(all(a[2] == b[1] for a, b in zip(rows, rows[1:])))
                self.assertTrue(all(r[2] > r[1] for r in rows))
                for k, total in ((3, 8), (5, 0.48)):
                    self.assertAlmostEqual(
                        math.fsum(r[k] * (r[2] - r[1]) for r in rows[n:]), total
                    )

    def test_graded_cli_and_limits(self):
        for n, g in ((1, 0), (29, 0), (3, -1), (4, math.nan), (4, math.inf), (4, 9)):
            with self.assertRaises(ValueError):
                step.graded_inlet(measured(point()), n, 0.1, g)
        output = io.StringIO()
        with patch.object(
            step.backstep_reference, "load", return_value=measured(point())
        ):
            with redirect_stdout(output):
                step.main(["measurements", "4", "0.1", "--grading", "2"])
        header, *rows = csv.reader(io.StringIO(output.getvalue()))
        self.assertEqual(header, "j,y_low,y_high,u,v_high,k,omega".split(","))
        self.assertEqual(len(rows), 36)
        self.assertEqual(float(rows[4][1]), 1)

    def test_missing_and_invalid_measurements(self):
        for ref, message in (
            (SimpleNamespace(profiles={1: [point()]}), "Missing measured inlet"),
            (measured(), "Missing measured inlet"),
            (measured(point(u=-0.5)), "Negative inlet velocity"),
            (measured(point(vv=-0.01)), "Negative inlet velocity or variance"),
            (measured(point(u=0)), "Inlet needs a positive volume flux"),
            (measured(point(uu=0, vv=0)), "Invalid inlet state at j=4"),
            (measured(point(v=math.inf)), "Expected finite ordered samples"),
            (measured(point(uu=math.nan)), "Expected finite ordered samples"),
            (measured(point(y=9)), "Expected finite ordered samples"),
            (measured(point(), point()), "Expected finite ordered samples"),
        ):
            with self.subTest(ref=ref), self.assertRaisesRegex(ValueError, message):
                step.inlet(ref, 4, 0.1)

    def test_reject_unsupported_grid_and_invalid_or_overflowing_length(self):
        ref = measured(point())
        for n in (0, 29, 1.5):
            with self.assertRaisesRegex(ValueError, "Expected 1 to 28 Y cells"):
                step.inlet(ref, n, 0.1)
        for length in (0, -0.1, 1.01, math.inf, math.nan):
            with self.assertRaisesRegex(ValueError, "Expected mixing length"):
                step.inlet(ref, 2, length)
        with self.assertRaisesRegex(ValueError, "Invalid inlet state at j=2"):
            step.inlet(ref, 2, 1e-320)

    def test_cli_loads_pinned_directory_and_writes_global_indices(self):
        output = io.StringIO()
        with patch.object(
            step.backstep_reference, "load", return_value=measured(point())
        ) as load:
            with redirect_stdout(output):
                step.main(["measurements", "2", "0.2"])
        load.assert_called_once_with(Path("measurements"))
        header, *rows = csv.reader(io.StringIO(output.getvalue()))
        self.assertEqual(header, ["n", "j", "u", "v_high", "k", "omega"])
        self.assertEqual(len(rows), 16)
        self.assertEqual(rows[0][:2], ["2", "2"])
        self.assertEqual(rows[-1][:2], ["2", "17"])
        self.assertEqual(float(rows[-1][3]), 0.0)


if __name__ == "__main__":
    unittest.main()
