"""Independent checks of the first-step reference and its CSV interface."""

import contextlib
import csv
import io
import math
from pathlib import Path
import tempfile
import unittest

import backstep_laminar as step


class ReferenceTests(unittest.TestCase):
    def test_stress_jumps_include_the_lip_and_outlet(self):
        du, dv = step.predictor(4)
        # First wet speeds over the step are 7/16, 15/16.
        self.assertEqual(du[0, 4], 0.0)
        self.assertEqual(du[1, 4], -6 / 16)
        self.assertEqual(du[4, 4], 1 / 16)
        self.assertEqual(du[4, 3], 0.0)
        self.assertEqual(du[5, 3], 7 / 16)
        self.assertEqual(du[16, 7], -14 / 16)
        self.assertEqual(dv[0, 5], 8 / 16)
        self.assertEqual(dv[3, 4], 0.0)
        self.assertEqual(dv[4, 4], 7 / 16)
        self.assertEqual(dv[15, 4], -7 / 16)

    def test_linear_pressure_drop_with_sources_at_both_left_boundaries(self):
        n = 4
        # A unit flux through the inlet and riser continues straight to
        # the outlet. This probes the gauge, step and outlet distance.
        rhs = {
            (i, j): float(i == 0 or (i == n and j < n)) for i, j in step.wet_cells(n)
        }
        solution = step.pressure(n, rhs)
        for (i, _), value in solution.items():
            self.assertAlmostEqual(value, 4 * n - i - 0.5, delta=2e-12)

    def test_force_sign_and_extrapolation_for_affine_pressure(self):
        # p(x,y) = 2 + 3x - y integrated on x=1 and y=1.
        n = 4
        p = {
            (i, j): 2 + 3 * (i + 0.5) / n - (j + 0.5) / n for i, j in step.wet_cells(n)
        }
        self.assertEqual(step.pressure_force(n, p), (-4.5, -2.5))

    def test_flux_conservation_and_initial_shear_refinement(self):
        for n in (4, 8, 16):
            ref = step.reference(n, 0.025 / n, 1, 0.01)
            self.assertEqual(len(ref.p), 7 * n * n)
            self.assertTrue(any(v != 0 for v in ref.v.values()))
            self.assertEqual(ref.shear_y, 0)
            self.assertAlmostEqual(1 - ref.shear_x / 0.04, 0.5 / n)
            # Midpoint quadrature of the inlet parabola is exact up to
            # the known 1/(3 n²) term. Every downstream section must agree.
            for i in range(4 * n + 1):
                flux = math.fsum(ref.u.get((i, j), 0) for j in range(2 * n)) / n
                self.assertAlmostEqual(flux, 2 / 3 + 1 / (3 * n**2), delta=1e-14)
            for i, j in ref.p:
                self.assertLess(abs(step.divergence(ref.u, ref.v, i, j)), 1e-14)


def synthetic_rows():
    # Generate a parser control with an accepted timestep below the request.
    n, dt = 4, 0.003
    s = step.reference(n, dt, 1, 0.01)
    meta = [n, dt, 1, 0.01, s.pressure_x, s.pressure_y, s.shear_x, s.shear_y]
    return [
        meta + [i, j, s.u[i, j], s.u[i + 1, j], s.v[i, j], s.v[i, j + 1], p]
        for (i, j), p in s.p.items()
    ]


def table(rows):
    stream = io.StringIO()
    writer = csv.writer(stream)
    writer.writerow(step.HEADER)
    writer.writerows(rows)
    stream.seek(0)
    return stream


class ComparisonTests(unittest.TestCase):
    def test_two_controls_and_detectable_perturbations(self):
        rows = synthetic_rows()
        with tempfile.TemporaryDirectory() as directory:
            clean = Path(directory) / "donor.csv"
            changed = Path(directory) / "centered.csv"
            clean.write_text(table(rows).getvalue())
            for row in rows:
                row[4] += 0.01
                row[7] -= 0.02
            rows[-1][11] += 0.001
            rows[0][-1] -= 0.03
            changed.write_text(table(rows).getvalue())
            output = io.StringIO()
            with contextlib.redirect_stdout(output):
                step.main([str(clean), str(changed)])
        baseline, perturbed = csv.DictReader(io.StringIO(output.getvalue()))
        self.assertEqual(baseline["file"], "donor.csv")
        self.assertEqual(float(baseline["dt"]), 0.003)
        self.assertAlmostEqual(float(baseline["shear_x_bias_pct"]), -12.5)
        for metric, error in (
            ("velocity_max_error_m_s", 0.001),
            ("pressure_max_error_pa", 0.03),
            ("pressure_force_error_n", 0.01),
            ("shear_force_error_n", 0.02),
            ("divergence_max_s_inv", 0.004),
        ):
            self.assertAlmostEqual(float(baseline[metric]), 0.0)
            self.assertAlmostEqual(float(perturbed[metric]), error)
        for metric in ("velocity_increment_relative_l2", "pressure_relative_l2"):
            self.assertEqual(float(baseline[metric]), 0)
            self.assertGreater(float(perturbed[metric]), 0)

    def test_reject_partial_or_duplicate_wet_cells(self):
        rows = synthetic_rows()
        for bad in ([], rows[:-1], rows + [rows[0]], rows[1:], [rows[0]] + rows):
            with self.assertRaises(ValueError):
                step.read_snapshot(table(bad))
        with self.assertRaises(ValueError):
            step.read_snapshot(io.StringIO("wrong header"))

    def test_reject_bad_metadata_nonfinite_values_and_conflicting_faces(self):
        for i, k, value in (
            (0, 0, 10000),
            (0, 1, 0),
            (0, 1, 1),
            (0, 3, -1),
            (1, 4, 123),
            (1, 8, 4),
            (1, 12, 123),
            (4, 10, 123),
            (0, 14, math.nan),
            (0, 10, -math.inf),
        ):
            with self.subTest(row=i, column=k, value=value):
                rows = synthetic_rows()
                rows[i][k] = value
                with self.assertRaises(ValueError):
                    step.read_snapshot(table(rows))


if __name__ == "__main__":
    unittest.main()
