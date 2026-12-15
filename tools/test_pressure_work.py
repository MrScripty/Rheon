"""Synthetic XYZ ledgers for the sealed-bracket pressure work checker."""

import csv
import io
import math
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import pressure_work as work


def measurements(backend="cpu-mg", n=32, shift=0.):
    # The missing box is 0.37 m square. The two remaining arms have a
    # combined volume of 0.08778 m³, independent of grid placement.
    rows = []
    for case, metric in [("hydro", "standard"), ("hydro", "adjoint"), ("flow", "standard"),
                         ("flow", "adjoint"), ("matched", "adjoint")]:
        standard = metric == "standard"
        analytic = standard or case == "matched"
        for d, axis in enumerate("xyz"):
            gradient = (1.1, -.43, .61)[d]
            blocked = (.002, .003, .004)[d]
            free = .91222 - 1/n - blocked
            exact = -.08778*gradient
            cell = exact + (.003, -.004, .012)[d]
            linear = exact if analytic else exact + (.04, .03, 0.)[d]
            end = -gradient*(1-1/n)
            # For the ordinary gradient, integrate it over active masses.
            force = -free*gradient if standard else end-cell
            power = (.006, -.003, .002)[d]
            defect = (.004, -.003, -.001)[d] if standard else 0.
            rows.append(dict(
                backend=backend, n=n, shift_cells=shift, case=case, metric=metric, axis=axis,
                iterations=12, divergence_s_inv=2e-10, pressure_rms_pa=1e-12 if analytic else .15,
                speed_rms_m_s=1e-13 if analytic else .02, speed_max_m_s=1e-12 if analytic else .03,
                free_volume_m3=free, blocked_volume_m3=blocked, constrained_volume_m3=1/n,
                flux_volume_m3=(cell-end)/gradient, free_force_n=force, free_power_w=power,
                divergence_power_w=power-defect, boundary_power_w=0., defect_power_w=defect,
                abs_defect_power_w=2*abs(defect), end_force_n=end, cell_force_n=cell,
                linear_force_n=linear, applied_force_n=end-force, exact_force_n=exact,
                kinetic_change_j=power/100-.0001, correction_j=.0001))
    return rows


class PressureWorkTests(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)

    def write(self, rows, name="run.csv"):
        path = self.folder/name
        with path.open("w", newline="") as stream:
            writer = csv.DictWriter(stream, fieldnames=measurements()[0].keys())
            writer.writeheader()
            writer.writerows(rows)
        return path

    def test_csv_order_signed_totals_and_force_error_norms(self):
        paths = [self.write(measurements()), self.write(measurements("cuda-mg", 256, -.75), "gpu.csv")]
        output = io.StringIO()
        with patch("sys.argv", ["pressure_work", *map(str, paths)]), patch("sys.stdout", output):
            work.main()
        rows = list(csv.DictReader(io.StringIO(output.getvalue())))
        self.assertEqual(len(rows), 10)
        self.assertEqual([r["case"] for r in rows], ["hydro", "hydro", "flow", "flow", "matched"]*2)
        self.assertEqual([r["backend"] for r in rows], ["cpu-mg"]*5+["cuda-mg"]*5)
        self.assertEqual((rows[-1]["shift_cells"], rows[-1]["n"]), ("-0.75", "256"))
        self.assertEqual((rows[0]["iterations"], rows[0]["metric"]), ("12", "standard"))
        for r in rows:
            self.assertAlmostEqual(float(r["free_power_w"]), .005)
            self.assertAlmostEqual(float(r["defect_power_w"]), 0.)
            self.assertAlmostEqual(float(r["kinetic_change_j"]), -.00025)
            self.assertAlmostEqual(float(r["correction_j"]), .0003)
            self.assertAlmostEqual(float(r["cell_error_l2_n"]), .013)
        self.assertAlmostEqual(float(rows[0]["abs_defect_power_w"]), .016)
        self.assertAlmostEqual(float(rows[0]["applied_error_l2_n"]), math.hypot(.0022, .00129, .00244))
        self.assertAlmostEqual(float(rows[1]["applied_error_l2_n"]), .013)
        self.assertAlmostEqual(float(rows[1]["linear_error_l2_n"]), .05)
        self.assertAlmostEqual(float(rows[1]["pressure_rms_pa"]), .15)
        self.assertAlmostEqual(float(rows[4]["linear_error_l2_n"]), 0.)

    def test_invalid_metadata_missing_rows_and_duplicate_runs(self):
        first = self.write(measurements())
        with self.assertRaisesRegex(ValueError, "Duplicate run"):
            work.audit([first, self.write(measurements(shift=-0.), "duplicate.csv")])
        for index, changes, message in [
            (0, dict(backend="other"), "backend"),
            (0, dict(n=15), "grid edge"), (0, dict(shift_cells=1.1), "shift"),
            (1, dict(shift_cells=.125), "Changed backend"),
            (3, dict(backend="cuda-mg"), "Changed backend"),
            (3, dict(case="flow"), "hydro/adjoint axis x"),
            (2, dict(axis="x"), "axis z"),
            (0, dict(iterations=2.1), "integer"), (1, dict(iterations=15), "metrics differ"),
            (1, dict(divergence_s_inv=2e-7), "Divergence"),
            (0, dict(speed_rms_m_s=-.1), "speed error"),
            (2, dict(speed_max_m_s=.2), "metrics differ"),
            (9, dict(pressure_rms_pa=math.inf), "Nonfinite"),
            (5, dict(free_power_w=math.nan), "Nonfinite"),
        ]:
            rows = measurements()
            rows[index].update(changes)
            with self.subTest(changes=changes), self.assertRaisesRegex(ValueError, message):
                work.audit([self.write(rows)])
        for altered, message in [(measurements()[:-1], "complete matched/adjoint z"),
                                 (measurements()*2, "trailing")]:
            with self.assertRaisesRegex(ValueError, message):
                work.audit([self.write(altered)])
        first.write_text("backend,axis\n")
        with self.assertRaisesRegex(ValueError, "header"):
            work.audit([first])

    def test_independent_per_axis_checks(self):
        for index, changes, message in [
            (0, dict(constrained_volume_m3=.2), "constrained volume"),
            (0, dict(free_volume_m3=.9), "fluid volume"),
            (0, dict(flux_volume_m3=0.), "flux or blocked"),
            (0, dict(flux_volume_m3=.6), "flux volume force"),
            (3, dict(flux_volume_m3=.6), "Geometry changed"),
            (0, dict(blocked_volume_m3=-.1), "flux or blocked"),
            (1, dict(exact_force_n=.1), "exact force"),
            (1, dict(free_force_n=-.4), "force reaction"),
            (6, dict(linear_force_n=.5), "linear force"),
            (12, dict(pressure_rms_pa=.01), "analytic pressure"),
            (12, dict(speed_max_m_s=.01), "analytic velocity"),
            (14, dict(linear_force_n=-.11), "linear force"),
            (7, dict(applied_force_n=.1, free_force_n=.3, end_force_n=.4), "blocked volume force"),
            (4, dict(cell_force_n=.01), "adjoint cell force"),
            (10, dict(divergence_power_w=.9), "pressure work"),
            (1, dict(boundary_power_w=.1), "boundary power"),
            (0, dict(abs_defect_power_w=.003), "absolute defect"),
            (5, dict(abs_defect_power_w=.01), "adjoint absolute defect"),
            (3, dict(defect_power_w=.001, abs_defect_power_w=.001, divergence_power_w=.005),
             "adjoint defect"),
            (5, dict(correction_j=-.01), "Negative energy"),
            (7, dict(kinetic_change_j=.1), "kinetic energy"),
        ]:
            rows = measurements()
            rows[index].update(changes)
            with self.subTest(changes=changes), self.assertRaisesRegex(ValueError, message):
                work.audit([self.write(rows)])

    def test_bad_last_file_leaves_output_empty(self):
        first = self.write(measurements())
        last = self.write(measurements(n=96)[:-1], "truncated.csv")
        output = io.StringIO()
        with patch("sys.argv", ["pressure_work", str(first), str(last)]), \
                patch("sys.stdout", output), patch("sys.stderr", io.StringIO()), \
                self.assertRaises(SystemExit) as exit_status:
            work.main()
        self.assertEqual(exit_status.exception.code, 2)
        self.assertEqual(output.getvalue(), "")


if __name__ == "__main__":
    unittest.main()
