"""Independent unit-inlet, transient ramp and fitted-grid checks."""

from contextlib import redirect_stderr, redirect_stdout
import csv
from importlib.util import find_spec
from io import StringIO
import json
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import bracket_inertia_audit as audit
from bracket_response import BUDGET, DUAL, OPEN, TRACES


# Exact binary fractions. For the unit-area inlet the cell reaction equals
# the mean inlet pressure minus the empty-duct pressure drop of one pascal.
PROBE = dict(
    backend="cpu-mg",
    n=8,
    applied_n=1 / 8,
    cell_n=5 / 32,
    linear_n=3 / 16,
    quadratic_n=7 / 32,
    inlet_pa=37 / 32,
    energy_m3=37 / 32,
    divergence_s_inv=0,
    iterations=3,
)
REFERENCE = dict(
    divisions=2,
    grading=2,
    wet_cells=232,
    lower_m3=5 / 32,
    upper_m3=7 / 32,
    width_m3=1 / 16,
    q1_m3=1 / 8,
    rt0_m3=1 / 4,
    potential_energy_m3=9 / 8,
    potential_inlet_m3=9 / 8,
    max_imbalance_m2=0,
    max_correction_m2=0,
    outlet_error_m2=0,
)


def write(path, fields, rows):
    with path.open("w", newline="", encoding="utf-8") as f:
        writer = csv.writer(f)
        writer.writerow(fields)
        writer.writerows(rows)


class AuditTests(unittest.TestCase):
    def setUp(self):
        root = TemporaryDirectory()
        self.addCleanup(root.cleanup)
        self.folder = Path(root.name)
        self.energy = self.folder / "reference.csv"
        self.projection = self.folder / "projection.csv"

    def test_intersect_before_reporting_signed_errors_for_each_pressure_method(self):
        other = dict(REFERENCE, grading=1, lower_m3=1 / 8, upper_m3=3 / 16)
        write(self.energy, REFERENCE, [REFERENCE.values(), other.values()])
        write(self.projection, PROBE, [PROBE.values()])
        args = ["audit", str(self.energy), str(self.projection)]
        out = StringIO()
        with patch.object(sys, "argv", args), redirect_stdout(out):
            audit.main()
        result = json.loads(out.getvalue())
        self.assertEqual(result["bounds_m3"], [5 / 32, 3 / 16])
        self.assertEqual(result["unit"], PROBE)
        for key, low, high, near, far in (
            ("applied", -100 / 3, -20, 20, 100 / 3),
            ("cell", -100 / 6, 0, 0, 100 / 6),
            ("linear", 0, 20, 0, 20),
            ("quadratic", 100 / 6, 40, 100 / 6, 40),
        ):
            with self.subTest(method=key):
                value = result["errors"][key]
                self.assertAlmostEqual(value["low_pct"], low)
                self.assertAlmostEqual(value["high_pct"], high)
                self.assertAlmostEqual(value["min_abs_pct"], near)
                self.assertAlmostEqual(value["max_abs_pct"], far)
        self.assertEqual(audit.errors(11 / 64, (5 / 32, 3 / 16))["min_abs_pct"], 0)

    def test_malformed_files_are_rejected_before_audit(self):
        for read, path, sample in (
            (audit.reference, self.energy, REFERENCE),
            (audit.projection, self.projection, PROBE),
        ):
            fields, row = list(sample), list(sample.values())
            for header, values, message in (
                (fields[::-1], row, "Unexpected header"),
                (fields, row[:-1], "Incomplete or extended row"),
                (fields, [*row, 0], "Incomplete or extended row"),
                (fields, [*row[:-1], "NaN"], "Nonfinite " + fields[-1]),
                (fields, [*row[:-1], "-inf"], "Nonfinite " + fields[-1]),
            ):
                with self.subTest(file=path.name, values=values):
                    write(path, header, [values])
                    with self.assertRaisesRegex(ValueError, message):
                        read(path)

    def test_reference_must_be_nonempty_unique_and_have_common_overlap(self):
        disjoint = dict(
            REFERENCE,
            grading=3,
            lower_m3=7 / 32 + 1 / 64,
            upper_m3=1 / 4,
            width_m3=1 / 64,
        )
        for rows, message in (
            ([], "Missing or disjoint"),
            ([REFERENCE, REFERENCE], "Inconsistent energy bounds"),
            ([REFERENCE, disjoint], "Missing or disjoint"),
        ):
            with self.subTest(rows=rows):
                write(self.energy, REFERENCE, [r.values() for r in rows])
                with self.assertRaisesRegex(ValueError, message):
                    audit.reference(self.energy)

    def test_reject_inconsistent_trial_geometry_energy_and_conservation(self):
        for change in (
            dict(grading=3.1),
            dict(divisions=2.5, wet_cells=29 * 2.5**3),
            dict(wet_cells=231),
            dict(width_m3=1 / 8),
            dict(rt0_m3=3 / 16),
            dict(potential_inlet_m3=1),
            dict(potential_energy_m3=-1, potential_inlet_m3=1 / 16),
            dict(lower_m3=3 / 32, width_m3=1 / 8),
            dict(max_imbalance_m2=1e-10),
            dict(max_correction_m2=-1e-4),
            dict(outlet_error_m2=1e-6),
        ):
            with self.subTest(change=change):
                write(self.energy, REFERENCE, [dict(REFERENCE, **change).values()])
                with self.assertRaisesRegex(ValueError, "Inconsistent energy bounds"):
                    audit.reference(self.energy)

    def test_projection_requires_one_converged_unit_result(self):
        for count in (0, 2):
            write(self.projection, PROBE, [PROBE.values()] * count)
            with (
                self.subTest(count=count),
                self.assertRaisesRegex(ValueError, "Expected one"),
            ):
                audit.projection(self.projection)
        for key, value in (
            ("n", 8.5),
            ("n", 257),
            ("backend", "unknown"),
            ("divergence_s_inv", 1e-6),
            ("iterations", 0),
            ("iterations", 1.5),
            ("applied_n", 0),
            ("quadratic_n", -1),
            ("cell_n", 1 / 8),
            ("energy_m3", 5 / 32),
        ):
            write(self.projection, PROBE, [{**PROBE, key: value}.values()])
            with (
                self.subTest(key=key, value=value),
                self.assertRaisesRegex(ValueError, "Invalid unit inlet"),
            ):
                audit.projection(self.projection)

    def ramp_files(self, shift=0):
        """Exact speed and volume for a cubic ramp to 0.5 m/s in 0.5 s."""
        history, budget, balance = [], [], []
        ledger = (*BUDGET, *DUAL, *TRACES, "integrated")
        # Six vertical faces and two caps split into rectangles, at eight
        # cells per metre. The quarter-cell shift preserves these counts.
        patches = 2 * (6 * 4 + 4 * 4 + 3 * 4 + 3 * 6 + 4 * 3)
        previous = start = volume = 0
        for step, (t, speed, cumulative, linear) in enumerate(
            (
                (1 / 8, 5 / 64, 7 / 2048, 1 / 4),
                (1 / 2, 1 / 2, 1 / 8, 1 / 2),
                (3 / 4, 1 / 2, 1 / 4, 5 / 8),
            ),
            1,
        ):
            dt = t - previous
            inlet = cumulative - volume
            shear = 1 / 128
            history.append([step, t, dt, linear, shear, inlet, inlet, 0, 0])
            # The inlet dual cells are half a voxel deep. Surface pressure
            # exceeds the applied reaction by 1/32 N throughout the run.
            prescribed = (speed - start) / 16
            applied = linear - 1 / 32
            transport = dt * (applied + shear) - prescribed
            b = dict.fromkeys(ledger, 0)
            b.update(
                step=step,
                time_s=t,
                dt_s=dt,
                pressure_x_n=linear,
                viscous_x_n=shear,
                inlet_start_m_s=start,
                inlet_end_m_s=speed,
                target_m_s=0.5,
                ramp_s=0.5,
                integrated=1,
                solid_pressure_x_ns=linear * dt,
                solid_viscosity_x_ns=shear * dt,
                prescribed_change_x_ns=prescribed,
                transport_x_ns=transport,
                dual_exterior_x_ns=transport,
                residual_x_ns=dt / 32,
                pressure_residual_x_ns=dt / 32,
                pressure_discretization_x_ns=dt / 32,
            )
            budget.append([b[k] for k in ledger])
            inlet_force = (speed - start) / (8 * dt)
            row = dict.fromkeys(audit.pressure.BALANCE, 0)
            row.update(
                step=step,
                time_s=t,
                dt_s=dt,
                edge=8,
                offset_x_cells=shift,
                wall_method="full-cell",
                patches=patches,
                cell_force_n=linear,
                force_n=applied,
                inlet_x_n=inlet_force,
                transport_x_n=applied - inlet_force + 1 / 16,
                viscosity_x_n=-1 / 16,
                fallback_x_n=-1 / 16,
            )
            for group in ("total", "unrefined"):
                row[group + "_patches"] = patches
                row[group + "_area_m2"] = 1.4198
                row[group + "_applied_x_n"] = applied
                for method in ("cell", "linear", "quadratic"):
                    row[f"{group}_{method}_x_n"] = linear
            balance.append([row[k] for k in audit.pressure.BALANCE])
            previous, start, volume = t, speed, cumulative
        write(self.folder / "history.csv", OPEN, history)
        write(self.folder / "budget.csv", ledger, budget)
        write(self.folder / "balance.csv", audit.pressure.BALANCE, balance)

    def test_nonuniform_endpoint_acceleration_and_startup_impulse(self):
        self.ramp_files()
        summary, trace = audit.ramp(self.folder, PROBE, (5 / 32, 7 / 32))
        self.assertEqual([r["acceleration_m_s2"] for r in trace], [5 / 8, 9 / 8, 0])
        self.assertEqual([r["applied_inlet_n"] for r in trace], [5 / 64, 9 / 64, 0])
        self.assertEqual([r["linear_inlet_n"] for r in trace], [15 / 128, 27 / 128, 0])
        self.assertEqual(trace[0]["lower_n"], 25 / 256)
        self.assertEqual(trace[1]["upper_n"], 63 / 256)
        self.assertEqual(trace[0]["applied_other_n"], 9 / 64)
        self.assertEqual(trace[1]["linear_other_n"], 37 / 128)
        for key, expected in dict(
            steps=3,
            time_s=3 / 4,
            inlet_lower_ns=5 / 64,
            inlet_upper_ns=7 / 64,
            applied_inlet_ns=1 / 16,
            linear_inlet_ns=3 / 32,
            applied_pressure_ns=13 / 64,
            linear_pressure_ns=7 / 32,
            wall_response_ns=-1 / 32,
            shear_ns=1 / 256,
            hold_applied_pressure_n=19 / 32,
            hold_linear_pressure_n=5 / 8,
            hold_wall_response_n=-1 / 16,
            hold_shear_n=1 / 128,
            max_inlet_difference_n=0,
        ).items():
            self.assertEqual(summary[key], expected, key)

    def test_ramp_requires_matching_pose_density_increments_and_total_impulse(self):
        for shift, change, message in (
            (1 / 4, {}, "unshifted bracket"),
            (0, dict(n=16), "same voxel density"),
            (0, dict(applied_n=0.15), "inlet contributions disagree"),
            # Below each absolute force tolerance but above the impulse tolerance.
            (0, dict(applied_n=0.125 + 2e-10), "Inlet impulse mismatch"),
        ):
            with self.subTest(shift=shift, change=change):
                self.ramp_files(shift)
                with self.assertRaisesRegex(ValueError, message):
                    audit.ramp(self.folder, dict(PROBE, **change), (5 / 32, 7 / 32))


@unittest.skipUnless(find_spec("numpy"), "Fitted grid requires NumPy")
class DriverTests(unittest.TestCase):
    def test_repeated_divisions_rejected_before_any_csv(self):
        import bracket_inertia as driver

        errors, output = StringIO(), StringIO()
        with (
            patch.object(sys, "argv", ["driver", "2", "2"]),
            redirect_stderr(errors),
            redirect_stdout(output),
        ):
            with self.assertRaises(SystemExit) as stop:
                driver.main()
        self.assertEqual(stop.exception.code, 2)
        self.assertIn("distinct division counts", errors.getvalue())
        self.assertEqual(output.getvalue(), "")

    def test_fitted_half_bracket_has_exact_dimensions_and_solid_volume(self):
        import numpy as np
        from bracket_inertia import fitted_grid

        for n, grading in ((1, 1), (5, 2.25), (6, 3)):
            with self.subTest(n=n, grading=grading):
                edges, wet = fitted_grid(n, grading)
                for axis in edges[:2]:
                    np.testing.assert_array_equal(axis[::n], [0, 0.21, 0.42, 0.79, 1])
                np.testing.assert_array_equal(edges[2][::n], [0, 0.28, 0.50])
                x, y, z = np.ix_(*((a[1:] + a[:-1]) / 2 for a in edges))
                inside = (0.21 < x) & (x < 0.79) & (0.21 < y) & (y < 0.79)
                solid = inside & ((x < 0.42) | (y < 0.42)) & (z > 0.28)
                np.testing.assert_array_equal(wet, ~solid)
                dx, dy, dz = np.ix_(*map(np.diff, edges))
                self.assertGreater(min(dx.min(), dy.min(), dz.min()), 0)
                self.assertAlmostEqual(2 * (dx * dy * dz)[~wet].sum(), 0.08778)
        for n, g in ((0, 1), (True, 2), (1.5, 2), (2, 0.99), (2, 3.1)):
            with (
                self.subTest(n=n, g=g),
                self.assertRaisesRegex(ValueError, "positive integer"),
            ):
                fitted_grid(n, g)

    @unittest.skipUnless(find_spec("scipy"), "Trial solves require SciPy")
    def test_full_duct_bounds_and_enrichment_round_trip(self):
        from bracket_inertia import evaluate

        # The continuous piecewise-linear potential with derivative -1/area
        # fits the trilinear space. Its lower bound is integral(dx/area)-1.
        trial = 0.42 + 0.21 / (1 - 0.58 * 0.44) + 0.37 / (1 - 0.21 * 0.44) - 1
        raw = evaluate(2, enrich=False)
        improved = evaluate(2)
        self.assertGreater(raw["lower_m3"], trial)
        self.assertAlmostEqual(
            raw["potential_energy_m3"], 1 + raw["lower_m3"], delta=1e-12
        )
        self.assertAlmostEqual(
            raw["potential_inlet_m3"], 1 + raw["lower_m3"], delta=1e-12
        )
        self.assertEqual(improved["q1_m3"], raw["lower_m3"])
        self.assertEqual(improved["rt0_m3"], raw["upper_m3"])
        self.assertGreater(improved["lower_m3"], raw["lower_m3"])
        self.assertLess(improved["upper_m3"], raw["upper_m3"])
        with TemporaryDirectory() as folder:
            path = Path(folder) / "trial.csv"
            write(path, improved, [improved.values()])
            self.assertEqual(
                audit.reference(path), (improved["lower_m3"], improved["upper_m3"])
            )

    @unittest.skipUnless(find_spec("scipy"), "Generalized eigenvalues require SciPy")
    def test_stretched_cell_stiffness_and_auxiliary_are_spectrally_equivalent(self):
        import numpy as np
        from scipy.linalg import eigvalsh
        from bracket_inertia import fitted_grid
        from bracket_inertia_potential import auxiliary, potential

        edges, wet = fitted_grid(2, grading=3)
        exact = []

        def capture(matrix, rhs):
            exact.append(matrix.toarray())
            return np.zeros_like(rhs)

        potential(edges, wet, capture)
        graph = auxiliary(edges, wet).toarray()
        for matrix in (exact[0], graph):
            np.testing.assert_array_equal(matrix, matrix.T)
            np.linalg.cholesky(matrix)
        # For a linear function the exact squared integral is between 1/3
        # and 1 times the endpoint rule. Each derivative has two such axes.
        spectrum = eigvalsh(exact[0], graph)
        self.assertGreaterEqual(spectrum[0], 1 / 9 - 1e-12)
        self.assertLess(spectrum[0], 0.2)
        self.assertAlmostEqual(spectrum[-1], 1, delta=1e-12)

    @unittest.skipUnless(
        find_spec("scipy") and find_spec("pyamg"), "AMG requires SciPy and PyAMG"
    )
    def test_preconditioned_solve_matches_direct_solution_of_exact_system(self):
        import numpy as np
        from scipy.sparse.linalg import spsolve
        from bracket_inertia import fitted_grid, solve
        from bracket_inertia_potential import auxiliary, potential

        edges, wet = fitted_grid(5, grading=3)
        builds = []

        def preconditioner():
            builds.append(True)
            return auxiliary(edges, wet)

        def compare(matrix, rhs):
            result = solve(matrix, rhs, auxiliary=preconditioner)
            np.testing.assert_allclose(
                result, spsolve(matrix, rhs), rtol=1e-9, atol=1e-11
            )
            return result

        potential(edges, wet, compare)
        self.assertEqual(len(builds), 1)


if __name__ == "__main__":
    unittest.main()
