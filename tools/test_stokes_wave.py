"""Synthetic interval budgets and single corruptions for the channel wave."""

import csv
import io
import math
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import stokes_wave as wave


def cycles(n=32, steps=4, transport="donor", backend="cpu-mg"):
    """Scalar decay of a unit-mass mode with signed work after diffusion.

    The independent fields below are error samples for the reductions,
    without any assumed improvement between the two wall rules.
    """
    dt = 0.032 / steps
    rows = []
    for rule, bound in (("half-cell", 0.024), ("quadratic", 0.072)):
        for i in range(1, steps + 1):
            u = (i - 1) * 0.002
            du = -0.5 * dt * u
            v = u + du
            next_u = (1 + (-1) ** i * 0.25) * v if i > 1 else 0.002
            rows.append(
                dict(
                    backend=backend,
                    n=n,
                    steps=steps,
                    transport=transport,
                    rule=rule,
                    step=i,
                    iterations=10 + i,
                    time_s=dt * i,
                    amplitude=math.sin(math.pi * 2 * i / steps),
                    speed_rms_m_s=i * 0.001,
                    speed_max_m_s=i * 0.003,
                    normal_max_m_s=i * 0.002,
                    pressure_rms_pa=i * 0.01,
                    pressure_max_pa=i * 0.03,
                    shear_rms_pa=i * 1e-5,
                    shear_max_pa=i * 4e-5,
                    wall_force_error_n=(i - 1) * 1e-6,
                    divergence_s_inv=1e-13,
                    bound_s_inv=bound * n * n,
                    before_j=0.5 * u**2,
                    viscous_j=0.5 * v**2,
                    dissipation_w=0.5 * u**2,
                    explicit_j=0.5 * du**2,
                    body_j=0.5 * (next_u**2 - v**2),
                    impulse_defect_ns=i * 1e-16,
                )
            )
    return rows


class WaveTests(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)

    def write(self, rows, name="run.csv"):
        path = self.root / name
        with path.open("w", newline="") as stream:
            writer = csv.DictWriter(stream, rows[0].keys())
            writer.writeheader()
            writer.writerows(rows)
        return path

    def test_complete_runs_and_temporal_reductions(self):
        primary = cycles()
        paths = [
            self.write(primary),
            self.write(cycles(16, 7, "centered", "cuda-mg"), "second.csv"),
            self.write(cycles(256, 160), "fine.csv"),
        ]
        rows = wave.audit(paths)
        self.assertEqual(len(rows), 2 * (4 + 7 + 160))
        self.assertLess(rows[2]["body_j"], 0.0)
        results = wave.summaries(rows)
        self.assertEqual(len(results), 6)
        self.assertEqual([r["rule"] for r in results], ["half-cell", "quadratic"] * 3)
        self.assertEqual(results[2]["transport"], "centered")
        self.assertEqual(results[2]["backend"], "cuda-mg")
        for result in results[:2]:
            self.assertEqual(result["iterations"], 50)
            self.assertAlmostEqual(result["speed_rms_m_s"], 0.001 * math.sqrt(7.5))
            self.assertAlmostEqual(result["pressure_rms_pa"], 0.01 * math.sqrt(7.5))
            self.assertAlmostEqual(result["shear_rms_pa"], 1e-5 * math.sqrt(7.5))
            self.assertAlmostEqual(result["wall_force_error_n"], 1e-6 * math.sqrt(3.5))
            self.assertEqual(result["normal_max_m_s"], 0.008)
            self.assertEqual(result["shear_max_pa"], 16e-5)
            self.assertEqual(result["impulse_defect_ns"], 4e-16)
            self.assertAlmostEqual(
                result["dissipation_j"], 0.008 * 2e-6 * 14, delta=1e-21
            )
            self.assertAlmostEqual(
                result["explicit_j"], 0.5 * 0.004**2 * 0.002**2 * 14, delta=1e-24
            )
            self.assertAlmostEqual(
                result["body_j"], sum(r["body_j"] for r in primary[:4]), delta=1e-20
            )
            self.assertLess(result["viscous_defect_j"], 1e-20)
        self.assertAlmostEqual(results[1]["stability_number"], 0.072 * 32**2 * 0.008)

    def test_invalid_intervals(self):
        for key, value, reason in (
            ("n", 31, "Expected an even grid edge"),
            ("n", 258, "Expected an even grid edge"),
            ("steps", 4097, "Invalid step count"),
            ("backend", "test", "Unknown pressure backend"),
            ("transport", "planar", "Unknown transport scheme"),
            ("transport", "centered", "Changed backend, grid, steps or transport"),
            ("rule", "half-cell", "Missing, repeated or out-of-order"),
            ("step", 3, "Missing, repeated or out-of-order"),
            ("step", "2.0", "Malformed step"),
            ("iterations", 0, "Invalid pressure iteration count"),
            ("iterations", 2001, "Invalid pressure iteration count"),
            ("time_s", 0.008, "Wrong interval endpoint"),
            ("amplitude", 1.0, "Wrong endpoint sine amplitude"),
            ("speed_rms_m_s", 0.02, "speed_rms_m_s exceeds its peak"),
            ("speed_max_m_s", 0.003, "Normal error exceeds the speed peak"),
            ("pressure_rms_pa", 0, "pressure_rms_pa too small for its peak"),
            ("shear_max_pa", 0.00001, "shear_rms_pa exceeds its peak"),
            ("wall_force_error_n", -1e-6, "Negative wall_force_error_n"),
            ("divergence_s_inv", 1.01e-7, "Excessive projected divergence"),
            ("impulse_defect_ns", 1.01e-10, "Excessive tangential impulse defect"),
            ("bound_s_inv", 0.024 * 32**2, "Wrong strain bound"),
            ("viscous_j", 0, "Inconsistent viscous energy"),
            ("dissipation_w", -1, "Negative dissipation_w"),
            ("explicit_j", 1e-7, "Explicit correction exceeds the strain bound"),
            ("explicit_j", 0, "Dissipation exceeds the velocity-increment bound"),
            ("body_j", -2e-6, "Body work leaves negative kinetic energy"),
            ("body_j", "nan", "Nonfinite body_j"),
            ("dissipation_w", "1e309", "Nonfinite dissipation_w"),
            ("before_j", "1_2", "Malformed before_j"),
        ):
            with self.subTest(key=key, value=value):
                rows = cycles()
                rows[5][key] = value
                with self.assertRaisesRegex(ValueError, f"line 7 — {reason}"):
                    wave.audit([self.write(rows)])

    def test_both_rules_start_at_rest(self):
        for index in (0, 4):
            for key in ("wall_force_error_n", "before_j"):
                rows = cycles()
                rows[index][key] = 1e-20
                with self.assertRaisesRegex(
                    ValueError, f"line {index + 2} — Each cycle must start from rest"
                ):
                    wave.audit([self.write(rows)])

    def test_shear_limit_from_direct_slab_means(self):
        # Align the velocity errors to add to the slope error on the
        # first tangential component at the largest possible amplitude.
        for n in (16, 36, 128):
            h = 1 / n
            f1, f2 = h**2 * (1 - h) ** 2, (2 * h) ** 2 * (1 - 2 * h) ** 2
            for quadratic in (False, True):
                speed = 1e-7
                a = 0.14 * f1 / h - speed
                b = 0.14 * (f2 - f1) / h + speed
                slope = (3.5 * a - 0.5 * b if quadratic else 2 * a) / h
                self.assertAlmostEqual(
                    wave.shear_limit(n, quadratic, -1, speed),
                    0.002 * (0.28 - slope),
                    delta=1e-18,
                )
        rows = cycles()
        # At reversal the continuous profile and the stencil bias vanish.
        rows[1]["shear_rms_pa"] = 0.00004
        wave.audit([self.write(rows)])
        rows[1]["shear_max_pa"] = 0.00078
        with self.assertRaisesRegex(ValueError, "line 3 — Shear error exceeds"):
            wave.audit([self.write(rows)])

    def test_missing_duplicate_or_unstable(self):
        rows = cycles()
        with self.assertRaisesRegex(ValueError, "Expected at least one wave run"):
            wave.audit([])
        with self.assertRaisesRegex(ValueError, "Incomplete pair of wave cycles"):
            wave.audit([self.write(rows[:-1])])
        with self.assertRaisesRegex(
            ValueError, "line 6 — Missing, repeated or out-of-order"
        ):
            wave.audit([self.write(rows[:4] + rows[:4])])
        path = self.write(rows)
        with self.assertRaisesRegex(ValueError, "Duplicate wave run"):
            wave.audit([path, path])
        with self.assertRaisesRegex(ValueError, "line 6 — Unstable viscous step"):
            wave.audit([self.write(cycles(n=64))])

    def test_cli_rejects_incomplete_input_before_summary(self):
        good = self.write(cycles())
        invalid = self.root / "bad.csv"
        for content, reason in (
            (
                good.read_text().replace("shear_max_pa", "shear_pa"),
                "line 1 — Invalid wave history header",
            ),
            (
                good.read_text().splitlines()[0] + "\n1,2,3\n",
                "line 2 — Expected a complete wave interval",
            ),
        ):
            invalid.write_text(content)
            out, err = io.StringIO(), io.StringIO()
            with (
                patch("sys.argv", ["stokes_wave.py", str(good), str(invalid)]),
                patch("sys.stdout", out),
                patch("sys.stderr", err),
                self.assertRaises(SystemExit) as failure,
            ):
                wave.main()
            self.assertEqual(failure.exception.code, 2)
            self.assertEqual(out.getvalue(), "")
            self.assertIn(f"bad.csv {reason}", err.getvalue())


if __name__ == "__main__":
    unittest.main()
