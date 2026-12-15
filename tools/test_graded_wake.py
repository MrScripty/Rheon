"""Independent window, region, clock and solver-mode comparison checks."""

import csv
from pathlib import Path
import tempfile
import unittest

from test_backstep_wake import example
from test_graded_backstep_compare import EDGES, fixture
from test_graded_balance import write
import graded_balance as balance
import graded_wake_compare as comparison
import graded_wake_study as study


class RegionalComparison(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.path = Path(tmp.name) / "run"
        fixture(self.path)
        # Profile U(x,j)=(x+1)*y_j+constant. The integral over depth
        # divided by section separation gives -0.5 y² for the next step.
        budgets, rows = [], []
        for step in range(1, 13):
            position = [step, step / 4, 0.25]
            budgets.append(position + [1, 0, 0.5, 0.25, 6.4, 6.4, 0, 0, 0, 0])
            for a, b in ((4, 6), (6, 10)):
                for j, y in enumerate(EDGES[1:4], 1):
                    volume = -0.5 * y * y * 0.25 * 0.8 * (b - a)
                    rows.append(position + [a, b, j, y] + [0] * 13 + [volume, 0])
        write(self.path / "budgets.csv", balance.BUDGETS, budgets)
        write(self.path / "balance.csv", balance.BALANCE, rows)

    def test_pressure_proxy_and_symmetric_split_use_their_own_samples(self):
        window = comparison.compare(example(), self.path, 3)
        self.assertEqual(len(window), 6)
        for row in window:
            self.assertEqual(row["run_flux_checks"], 12)
            self.assertLess(row["run_max_flux_error_m_s"], 1e-14)
            self.assertEqual(row["pressure_pa"], 0.0)
            self.assertAlmostEqual(row["floor_pressure_pa"], -row["y"])
            for side, key in (("left", "x0"), ("right", "x1")):
                x, y = row[key], row["y"]
                u, v = (x + 1) * y + 1, 3 * y - 2 * x - 2
                a, b = row[side + "_observed_u"], row[side + "_observed_v"]
                self.assertAlmostEqual(u, row[side + "_u"])
                self.assertAlmostEqual(v, row[side + "_v"])
                self.assertAlmostEqual(
                    row[side + "_u_effect_pa"], 0.5 * (u - a) * (v + b)
                )
                self.assertAlmostEqual(
                    row[side + "_v_effect_pa"], 0.5 * (v - b) * (u + a)
                )
                self.assertAlmostEqual(
                    row[side + "_u_effect_pa"] + row[side + "_v_effect_pa"],
                    u * v - a * b,
                )
        chunks = comparison.compare(example(), self.path, 1)
        self.assertEqual([r["end_s"] for r in chunks[::6]], [1, 2, 3])
        self.assertEqual(
            [r["floor_pressure_pa"] for r in chunks[::6]], [0.0, -0.125, -0.25]
        )

    def test_one_plane_only_as_an_explicit_special_case(self):
        with (self.path / "metadata.csv").open() as f:
            header, mesh = csv.reader(f)
        for n in (1, 2, 3, 257):
            mesh[4] = n
            write(self.path / "metadata.csv", ",".join(header), [mesh])
            if n == 1:
                self.assertEqual(len(comparison.compare(example(), self.path, 3)), 6)
            else:
                with self.assertRaises(ValueError):
                    comparison.compare(example(), self.path, 3)

    def test_incomplete_or_different_clocks_are_rejected(self):
        path = self.path / "walls.csv"
        lines = path.read_text().splitlines()
        lines[-1] = "13," + lines[-1].split(",", 1)[1]
        path.write_text("\n".join(lines))
        with self.assertRaisesRegex(ValueError, "wall"):
            comparison.compare(example(), self.path, 3)


class Campaign(unittest.TestCase):
    def test_every_accepted_step_is_split_exactly_in_half(self):
        base = list(study.schedule(False))
        fine = list(study.schedule(True))
        self.assertEqual(len(base), 6480)
        self.assertEqual(len(fine), 12960)
        self.assertEqual(fine[-1][1], 120)
        for i, t, dt in base:
            self.assertEqual(fine[2 * i - 2], (2 * i - 1, t - dt / 2, dt / 2))
            self.assertEqual(fine[2 * i - 1], (2 * i, t, dt / 2))

    def test_distinct_controls_and_no_unstable_run_in_matrix(self):
        cases = list(study.cases())
        self.assertEqual(len(cases), 29)
        self.assertEqual(len({c.folder(Path(".")) for c in cases}), len(cases))
        self.assertEqual(len({c.name for c in cases}), len(cases))
        self.assertEqual(len([c for c in cases if c.half]), 8)
        for case in cases:
            if case.below == 20 and case.x == 8 and case.mode == "limited":
                self.assertTrue(case.half)
            if case.nz == 1:
                self.assertEqual(case.outlet, 14)


if __name__ == "__main__":
    unittest.main()
