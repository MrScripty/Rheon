"""Test matching force intervals, independent conservation checks and bad histories."""

import csv
import json
import math
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest

import prism_history as history


def _voxel():
    # Four equal intervals. Integrating the ramp gives 3/2048 and 13/2048 m³.
    momentum = [0, 0.25, 0.5, 0.5, 0.5]
    for i, volume in enumerate([3 / 2048, 13 / 2048, 1 / 128, 1 / 128]):
        delta = momentum[i + 1] - momentum[i]
        prescribed = 1 / 128 if i < 2 else 0
        backflow = 1 / 512 if i == 2 else 0
        # Reaction = pressure + 1/4 + 1/2 + 1/8 - 1/16 + 3/8.
        pressure = i + 1
        reaction = (pressure + 19 / 16) / 32
        yield dict(
            backend="cpu-mg",
            n=8,
            steps=4,
            scheme="donor",
            shift_x_cells=-1,
            step=i + 1,
            time_s=(i + 1) / 32,
            dt_s=1 / 32,
            pressure_n=pressure,
            shear_n=0.5,
            applied_pressure_n=pressure + 0.25,
            normal_n=1 / 8,
            constrained_shear_n=-1 / 16,
            dual_blocked_n=-3 / 8,
            closure_ns=0,
            divergence_s_inv=0,
            iterations=17,
            momentum_before_ns=momentum[i],
            momentum_after_ns=momentum[i + 1],
            transport_ns=1 / 256,
            dual_exterior_ns=1 / 256,
            prescribed_change_ns=prescribed,
            exterior_pressure_ns=delta + reaction - prescribed - 3 / 256,
            exterior_viscosity_ns=2 / 256,
            inlet_m3=volume,
            outlet_m3=volume + backflow,
            backflow_m3=backflow,
            lift_n=0,
            span_force_n=0,
        )


def _reference(steps=8):
    def speed(j):
        s = min(2 * j / steps, 1)
        return 0.75 * s**2 - 0.5 * s**3

    dt = 1 / (8 * steps)
    for i in range(steps):
        volume = (speed(i) + speed(i + 1)) * dt / 2
        # Every pair agrees in mean with the voxel history. Taking only
        # the second sample would systematically overestimate the force.
        pressure = 1 + i // 2 + (-1, 1)[i % 2] / 8
        yield dict(
            divisions=8,
            grading=2.5,
            steps=steps,
            shift_m=-0.125,
            step=i + 1,
            time_s=(i + 1) * dt,
            dt_s=dt,
            pressure_n=pressure,
            shear_n=0.5,
            weak_drag_n=pressure + 0.5,
            inlet_m3=volume,
            outlet_m3=volume,
            divergence_m2_s=0,
        )


def _write(path, data):
    with path.open("w", encoding="utf-8", newline="") as f:
        writer = csv.DictWriter(f, list(data[0]))
        writer.writeheader()
        writer.writerows(data)


class PrismHistoryTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.ref = Path(directory.name) / "reference.csv"
        self.trial = Path(directory.name) / "trial.csv"
        _write(self.ref, list(_reference()))
        _write(self.trial, list(_voxel()))

    def compare(self):
        return history.compare(self.ref, self.trial)

    def test_interval_averages_and_independent_drag_reactions(self):
        result = self.compare()
        self.assertEqual(result["shift_m"], -0.125)
        self.assertEqual(result["reference_steps"], 8)
        self.assertEqual(result["steps"], 4)
        for window, mean in [("ramp", 2), ("hold", 4)]:
            w = result[window]
            for key in ("pressure", "shear", "drag", "direct_drag"):
                self.assertEqual(w[key]["rms_error_n"], 0)
            self.assertEqual(w["drag"]["impulse_ns"], mean / 16)
            self.assertEqual(w["drag"]["reference_impulse_ns"], mean / 16)
            self.assertEqual(w["applied_pressure"]["mean_error_n"], 0.25)
            self.assertEqual(w["applied_shear"]["mean_error_n"], 1 / 16)
            self.assertEqual(w["applied_drag"]["mean_error_n"], 11 / 16)
        r = result["intervals"][2]
        self.assertEqual(r["reference_pressure_n"], 3)
        self.assertEqual(r["drag_n"], 3.5)
        self.assertEqual(r["applied_drag_n"], 3 + 19 / 16)

    def test_weak_drag_and_direct_integrals_have_distinct_targets(self):
        rows = list(_reference())
        for r, change in zip(rows, [2, 2, -1, -1, 0, 0, 0, 0], strict=True):
            r["weak_drag_n"] += change
        _write(self.ref, rows)
        w = self.compare()["ramp"]
        self.assertEqual(w["pressure"]["rms_error_n"], 0)
        self.assertEqual(w["shear"]["rms_error_n"], 0)
        for key in ("drag", "direct_drag"):
            stats = w[key]
            self.assertEqual(stats["reference_mean_n"], 2.5)
            self.assertEqual(stats["mean_error_n"], -0.5)
            self.assertEqual(stats["mean_error_pct"], -20)
            self.assertEqual(stats["abs_mean_error_n"], 0.5)
            self.assertEqual(stats["mean_abs_error_n"], 1.5)
            self.assertAlmostEqual(stats["rms_error_n"], math.sqrt(2.5))
            self.assertAlmostEqual(stats["rms_error_pct"], 100 * math.sqrt(5 / 14.5))

    def test_zero_reference_has_no_relative_error(self):
        _write(self.ref, [dict(r, shear_n=0) for r in _reference()])
        stats = self.compare()["ramp"]["shear"]
        self.assertEqual(stats["mean_error_n"], 0.5)
        self.assertIsNone(stats["mean_error_pct"])
        self.assertIsNone(stats["rms_error_pct"])

    def test_force_and_impulse_signs_checked_against_external_balance(self):
        for key in (
            "applied_pressure_n",
            "shear_n",
            "normal_n",
            "constrained_shear_n",
            "dual_blocked_n",
            "dual_exterior_ns",
            "exterior_pressure_ns",
            "exterior_viscosity_ns",
        ):
            with self.subTest(key=key):
                rows = list(_voxel())
                rows[1][key] *= -1
                _write(self.trial, rows)
                with self.assertRaisesRegex(
                    ValueError, "^Inconsistent X momentum closure at step 2$"
                ):
                    self.compare()

    def test_production_rejects_invalid_step_quantities(self):
        for key, value, reason in (
            ("prescribed_change_ns", 0, "Wrong prescribed half-cell impulse"),
            ("momentum_before_ns", 0, "Discontinuous momentum"),
            ("momentum_after_ns", 0, "Inconsistent integrated momentum"),
            ("inlet_m3", 1 / 128, "Inconsistent inlet volume"),
            ("outlet_m3", 0, "Unbalanced opening volumes"),
            ("backflow_m3", -1, "Unbalanced opening volumes"),
            ("step", 3, "Inconsistent clock"),
            ("time_s", 0.058, "Inconsistent clock"),
            ("dt_s", 0.031, "Inconsistent clock"),
            ("iterations", "1.5", "Invalid iterations"),
            ("pressure_n", "nan", "Invalid pressure_n"),
            ("backend", "cuda-mg", "Changed run settings"),
            ("scheme", "centered", "Changed run settings"),
            ("n", 16, "Changed run settings"),
            ("shift_x_cells", 0, "Changed run settings"),
            ("closure_ns", 1e-9, "Failed voxel diagnostics"),
            ("lift_n", 1e-6, "Failed voxel diagnostics"),
            ("span_force_n", -1e-6, "Failed voxel diagnostics"),
            ("divergence_s_inv", -1e-12, "Failed voxel diagnostics"),
            ("iterations", 2001, "Failed voxel diagnostics"),
        ):
            with self.subTest(key=key):
                rows = list(_voxel())
                rows[1][key] = value
                _write(self.trial, rows)
                with self.assertRaisesRegex(ValueError, f"^{reason} at step 2$"):
                    self.compare()

    def test_run_settings_and_relative_placement(self):
        for key, value, reason in (
            ("n", 12, "Invalid prism grid or placement"),
            ("shift_x_cells", -4, "Invalid prism grid or placement"),
            ("shift_x_cells", 0, "Prism locations differ"),
            ("scheme", "other", "Unsupported voxel backend or scheme"),
            ("backend", "other", "Unsupported voxel backend or scheme"),
        ):
            with self.subTest(key=key):
                _write(self.trial, [{**r, key: value} for r in _voxel()])
                with self.assertRaisesRegex(ValueError, f"^{reason}$"):
                    self.compare()

    def test_reference_validates_grid_clock_flux_and_convergence(self):
        for key, value in [("divisions", 0), ("grading", 5), ("shift_m", 0.5)]:
            with self.subTest(key=key):
                _write(self.ref, [{**r, key: value} for r in _reference()])
                with self.assertRaisesRegex(ValueError, "^Invalid reference mesh$"):
                    self.compare()
        for key, value, reason in (
            ("divergence_m2_s", 1e-8, "Invalid weak divergence"),
            ("weak_drag_n", "inf", "Invalid weak_drag_n"),
            ("grading", 3, "Changed run settings"),
            ("inlet_m3", 0, "Inconsistent inlet volume"),
            ("outlet_m3", 0, "Unbalanced opening volumes"),
        ):
            with self.subTest(key=key):
                rows = list(_reference())
                rows[1][key] = value
                _write(self.ref, rows)
                with self.assertRaisesRegex(ValueError, f"^{reason} at step 2$"):
                    self.compare()
        _write(self.ref, list(_reference(6)))
        with self.assertRaisesRegex(
            ValueError,
            "^Reference step count must be a multiple of the production count$",
        ):
            self.compare()

    def test_headers_and_history_must_be_complete(self):
        for path in (self.ref, self.trial):
            text = path.read_text()
            header, first, rest = text.split("\n", 2)
            for content, reason in (
                (text.replace("shear_n", "shear", 1), "Unexpected header"),
                (f"{header}\n{first},extra\n{rest}", "Wrong column count at step 1"),
                (
                    f"{header}\n{first.rsplit(',', 1)[0]}\n{rest}",
                    "Wrong column count at step 1",
                ),
                (text.rsplit("\n", 2)[0], "Incomplete history"),
            ):
                with self.subTest(path=path, reason=reason):
                    path.write_text(content)
                    with self.assertRaisesRegex(ValueError, "^" + reason):
                        self.compare()
            path.write_text(text)

    def test_cli_standard_library_result_and_rejection_without_partial_json(self):
        def run():
            return subprocess.run(
                [sys.executable, "-B", "-S", history.__file__, self.ref, self.trial],
                text=True,
                capture_output=True,
                check=False,
            )

        good = run()
        self.assertEqual(good.returncode, 0, good.stderr)
        self.assertEqual(json.loads(good.stdout), self.compare())
        _write(self.trial, list(_voxel())[:-1])
        bad = run()
        self.assertEqual(bad.returncode, 2)
        self.assertEqual(bad.stdout, "")
        self.assertIn(f"Incomplete history in {self.trial}", bad.stderr)


if __name__ == "__main__":
    unittest.main()
