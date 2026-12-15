"""Impulse signs, unequal time steps and completeness of both wake regions."""

from contextlib import redirect_stderr, redirect_stdout
import csv
import io
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import graded_balance as balance


def write(path, header, rows):
    with path.open("w", newline="") as stream:
        writer = csv.writer(stream)
        writer.writerow(header.split(","))
        writer.writerows(rows)


class BalanceTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.metadata = [[1, 11, 0.75, 2, 4, 1.5, 4, 2]]
        self.inlet = [
            [0, 0, 0.375, 0, 0, 1e-6, 10],
            [1, 0.375, 1, 0, 0, 1e-6, 10],
            [2, 1, 5, 0.25, 0, 0, 10],
            [3, 5, 9, 0.25, 0, 0, 10],
        ]
        self.budgets = []
        self.rows = []
        # Known impulses integrate nonuniform loads. The two sides at
        # x/H = 6 have opposite advective, pressure and normal components.
        elapsed = 0
        for step, (time, dt, scale) in enumerate(
            [(0.25, 0.25, 1), (1, 0.75, 6), (1.5, 0.5, 8), (2, 0.5, 0)], 1
        ):
            clock = [step, time, dt]
            self.budgets.append(clock + [2, 0, 0.3, 0.2, 3, 3, 0, 0, 0, 0])
            for j, y in [(1, 0.375), (2, 1)]:
                for x0, x1, ends, top, change in [
                    (4, 6, [8, -3, 10, -11, -2, 3], 7 * j, 9 + 7 * j),
                    (6, 10, [3, -7, 11, -14, -3, 1], -7 * j, -5 - 7 * j),
                ]:
                    self.rows.append(
                        clock
                        + [x0, x1, j, y, change * elapsed, change * (elapsed + scale)]
                        + [v * scale for v in ends + [top, 2, 3, -1, 123, -2, 0]]
                    )
            elapsed += scale
        self.save()

    def save(self):
        write(self.root / "metadata.csv", balance.METADATA, self.metadata)
        write(self.root / "inlet.csv", balance.INLET, self.inlet)
        write(self.root / "budgets.csv", balance.BUDGETS, self.budgets)
        write(self.root / "balance.csv", balance.BALANCE, self.rows)

    def rejected(self, diagnostic, window="1"):
        self.save()
        out, err = io.StringIO(), io.StringIO()
        with (
            redirect_stdout(out),
            redirect_stderr(err),
            self.assertRaises(SystemExit) as result,
        ):
            balance.main([str(self.root), "--window", window])
        self.assertEqual(result.exception.code, 2)
        self.assertEqual(out.getvalue(), "")
        self.assertTrue(err.getvalue().rstrip().endswith(diagnostic), err.getvalue())

    def test_impulses_time_and_horizontal_area_under_unequal_steps(self):
        out = balance.summarize(self.root, 1)
        self.assertEqual(len(out), 8)
        for idx, row in enumerate(out):
            second = idx // 4
            left = idx % 4 < 2
            j = idx % 2 + 1
            area = 3 if left else 6
            change = 9 + 7 * j if left else -5 - 7 * j
            scale = 8 if second else 7
            self.assertEqual(row["start_s"], second)
            self.assertEqual(row["end_s"], second + 1)
            self.assertEqual(row["steps"], 2)
            self.assertEqual(row["first_step"], 2 * second + 1)
            self.assertEqual(row["last_step"], 2 * second + 2)
            self.assertEqual(row["x0"], 4 if left else 6)
            self.assertEqual(row["x1"], 6 if left else 10)
            self.assertEqual(row["y"], 0.375 if j == 1 else 1)
            self.assertEqual(row["j"], j)
            self.assertEqual(row["area_m2"], area)
            self.assertEqual(row["before_ns"], change * (7 if second else 0))
            self.assertEqual(row["after_ns"], change * (15 if second else 7))
            for name, impulse in [
                ("storage", change),
                ("advective", 5 if left else -4),
                ("pressure", -1 if left else -3),
                ("normal", 1 if left else -2),
                ("left_advective", 8 if left else 3),
                ("right_advective", -3 if left else -7),
                ("left_pressure", 10 if left else 11),
                ("right_pressure", -11 if left else -14),
                ("left_normal", -2 if left else -3),
                ("right_normal", 3 if left else 1),
                ("top_advection", (7 if left else -7) * j),
                ("top_molecular", 2),
                ("top_modeled", 3),
                ("top_shear", 5),
                ("wall", -1),
                ("top_centered", 123),
                ("residual", 0),
            ]:
                self.assertEqual(row[f"{name}_ns"], impulse * scale)
                self.assertEqual(row[f"{name}_pa"], impulse * scale / area)
            self.assertEqual(row["top_volume_m3"], -2 * scale)
            self.assertEqual(row["top_v_m_s"], -2 * scale / area)
            self.assertEqual(row["max_abs_residual_ns"], 0)

    def test_whole_run_optimized_cli_from_unrelated_directory(self):
        command = [
            sys.executable,
            "-B",
            "-S",
            "-O",
            str(Path(balance.__file__).resolve()),
            ".",
        ]
        result = subprocess.run(
            command, cwd=self.root, text=True, capture_output=True, check=True
        )
        out = list(csv.DictReader(io.StringIO(result.stdout)))
        self.assertEqual(len(out), 4)
        row = out[0]
        self.assertEqual(float(row["duration_s"]), 2)
        self.assertEqual(float(row["storage_pa"]), 40)
        self.assertEqual(float(row["top_v_m_s"]), -5)

    def test_exact_coverage_of_each_layer_and_section(self):
        self.rows.pop()
        self.rejected("Missing balance at step 4")
        self.rows.append(self.rows[-1])
        self.rejected("Duplicate or invalid region at step 4")

    def test_unexpected_trailing_history(self):
        self.rows.append(self.rows[-1])
        self.rejected("Extra balance rows after final step")

    def test_step_identity_and_interval_alignment(self):
        self.rows[0][1] = 0.25000000000000006
        self.save()
        self.assertEqual(len(balance.summarize(self.root)), 4)
        self.rows[0][2] = 0.5
        self.rejected("Balance clock mismatch at step 1")
        self.rows[0][2] = 0.25
        self.rows[0][0] = 2
        self.rejected("Balance clock mismatch at step 1")

    def test_budget_discontinuity_and_truncated_run(self):
        self.rows = self.rows[:8]
        self.budgets = self.budgets[:2]
        self.rejected("Incomplete accepted clock")
        self.budgets[1][2] = 0.5
        self.rejected("Invalid accepted clock at step 2")

    def test_wrong_height_and_metadata(self):
        self.rows[0][6] = 0.4
        self.rejected("Duplicate or invalid region at step 1")
        self.rows[0][6] = 0.375
        self.metadata[0][7] = 1
        self.rejected("Invalid inlet extent, step height or flow")

    def test_nonfinite_alternative_flux_and_malformed_row(self):
        self.rows[-1][19] = "NaN"
        self.rejected("Invalid balance.csv row at line 17")
        self.rows[-1][19] = 0
        self.rows[-1].pop()
        self.rejected("Invalid balance.csv row at line 17")

    def test_unbalanced_impulse_even_with_reported_zero(self):
        self.rows[0][15] += 1
        self.rejected("Momentum imbalance at step 1, x0=4, j=1")

    def test_reported_residual_must_match_actual(self):
        self.rows[0][-1] = 1e-11
        self.rejected("Momentum imbalance at step 1, x0=4, j=1")

    def test_shared_terms_cancel_individually(self):
        # Keeping each volume's net impulse fixed cannot mask a mismatch.
        for index, term in [(10, "advective"), (12, "pressure"), (14, "normal")]:
            with self.subTest(term=term):
                self.rows[0][index] += 1
                self.rows[0][15] -= 1
                self.rejected(f"Unbalanced shared {term} at step 1, j=1")
                self.rows[0][index] -= 1
                self.rows[0][15] += 1

    def test_wall_does_not_depend_on_top_height(self):
        self.rows[2][18] += 1
        self.rows[2][15] -= 1
        self.rejected("Inconsistent wall at step 1, x0=4, j=2")

    def test_continuity_between_windows(self):
        self.rows[8][7] += 1
        self.rows[8][8] += 1
        self.rejected("Discontinuous storage at step 3, region (4, 6, 1)")

    def test_inventory_with_constant_offset_breaks_initial_condition(self):
        for row in self.rows:
            row[7] += 2
            row[8] += 2
        self.rejected("Discontinuous storage at step 1, region (4, 6, 1)")

    def test_applied_inflow_must_match_span_and_layer_widths(self):
        self.metadata[0][5] = 3
        self.rejected("Invalid budget at step 1")

    def test_window_requires_full_intervals(self):
        for arg in ["0", "-1", "3"]:
            self.rejected(
                "Window must be a positive integer dividing the duration", arg
            )


if __name__ == "__main__":
    unittest.main()
