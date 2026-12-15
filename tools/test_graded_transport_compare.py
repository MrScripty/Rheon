"""Controls for paired transport scores, time histories, and disturbance data."""

from contextlib import redirect_stderr, redirect_stdout
import csv
import io
from itertools import pairwise
import math
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import graded_inlet_compare as inlet
import graded_transport_compare as paired
from test_graded_backstep_compare import EDGES, reference, write


def fixture(path, mode, *, amplitude=0.0, change_dt=False, samples=20):
    path.mkdir(parents=True, exist_ok=True)
    write(
        path / "metadata.csv",
        paired.graded.META,
        [(2, 14, 0.5, samples, 5, 1, len(EDGES) - 1, 3)],
    )
    write(
        path / "inlet.csv",
        paired.graded.INLET,
        [
            (j, lo, hi, int(lo >= 1), 0, 1e-6, 10)
            for j, (lo, hi) in enumerate(pairwise(EDGES))
        ],
    )
    limited = mode == "limited"
    budgets, profiles, walls = [], [], []
    initial = [
        0,
        0,
        mode,
        amplitude,
        *([0] * 9),
        0,
        0.3 * amplitude,
        0.4 * amplitude,
        0.5 * amplitude,
    ]
    transport = [initial]
    for time in range(1, samples + 1):
        # Identical end times and step counts can hide different dt histories.
        elapsed = time - 1
        intervals = (0.25, 0.5, 0.25) if change_dt and time == 1 else (0.25, 0.25, 0.5)
        for dt in intervals:
            elapsed += dt
            step = len(budgets) + 1
            attempts = 2 if step == 1 else 1
            budgets.append(
                (step, elapsed, dt, attempts, 1e-12, 0.4, 0.5, 8, 8, 0, 0, 0, -1e-14)
            )
        sign = 1 if time % 2 else -1
        for x in (1, 4, 6, 10):
            for j, (lo, hi) in enumerate(pairwise(EDGES)):
                y = (lo + hi) / 2
                u = (x + 1) * y + x + sign
                v = 3 * y - 2 * x - 2 * sign
                profiles.append((step, time, x, j, y, u, v))
        root = 4 + 0.125 * limited + (time > 10)
        for i in range(36):
            x = (i + 0.5) / 2 - 4
            p = (10 if x < 0 else 20) + x
            walls.append((step, time, i, x, p / 2, (30 + x) / 2, (x - root) / 2, 0))
        work, mix = (0.25, 0.125) if limited else (0, 0)
        transport.append(
            (
                step,
                time,
                mode,
                amplitude,
                0,
                0,
                0,
                8,
                0,
                2,
                0.5,
                work,
                mix,
                0,
                0.3 * time,
                0.4 * time,
                0.5 * time,
            )
        )
    for name, header, rows in (
        ("budgets", paired.BUDGET, budgets),
        ("profiles", paired.graded.PROFILES, profiles),
        ("walls", paired.graded.WALLS, walls),
        ("transport", paired.TRANSPORT, transport),
    ):
        write(path / f"{name}.csv", header, rows)


class PairedTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.donor = Path(tmp.name) / "donor" / "base"
        self.limited = Path(tmp.name) / "limited" / "base"
        fixture(self.donor, "donor")
        fixture(self.limited, "limited")
        self.ref = reference()
        # One covered observation at x=1, four at each other station.
        self.ref.profiles[1] = self.ref.profiles[1][:2]

    def rows(self):
        return list(paired.pair(self.ref, self.donor, self.limited))

    def cli(self, *names):
        with patch.object(paired.backstep_reference, "load", return_value=self.ref):
            paired.main(
                ["ref", str(self.donor.parent), str(self.limited.parent), *names]
            )

    def test_cli_legacy_donor_and_weighted_station_scores(self):
        (self.donor / "transport.csv").unlink()
        out = io.StringIO()
        with redirect_stdout(out):
            self.cli()
        first, last = csv.DictReader(io.StringIO(out.getvalue()))
        self.assertEqual(first["case"], "base")
        self.assertEqual(first["scalar_x"], "donor")
        self.assertEqual(first["dt_history"], "matched")
        self.assertEqual((first["first_time"], last["last_time"]), ("1", "20"))
        self.assertEqual(first["donor_advection_loss_j"], "")
        self.assertEqual(last["donor_wake_rms_m_s"], "")
        self.assertEqual(first["donor_reattachment_shift"], "")
        self.assertAlmostEqual(float(last["donor_reattachment_shift"]), 1.0)
        self.assertAlmostEqual(float(first["limited_reattachment"]), 4.125)
        self.assertAlmostEqual(float(first["donor_cf_rms"]), 0)
        self.assertAlmostEqual(float(first["limited_cf_rms"]), 0.125)
        self.assertAlmostEqual(float(first["limited_bottom_cp_rms"]), 3 / math.sqrt(5))
        self.assertAlmostEqual(float(first["donor_top_cp_rms"]), math.sqrt(2))
        expected = math.sqrt((1 + 4 * (16 + 36 + 100)) / 13)
        for mode in ("donor", "limited"):
            self.assertEqual(first[f"{mode}_first_step"], "3")
            self.assertEqual(first[f"{mode}_steps"], "30")
            self.assertAlmostEqual(float(first[f"{mode}_u_rms"]), expected)
            self.assertAlmostEqual(float(first[f"{mode}_v_rms"]), 0)
            for x in (1, 4, 6, 10):
                self.assertAlmostEqual(float(first[f"{mode}_u_rms_{x}"]), x)

    def test_scalar_choice_is_independent_of_momentum_and_visible_in_each_window(self):
        original = self.rows()
        left = self.donor / "scalar_transport.csv"
        right = self.limited / "scalar_transport.csv"
        left.write_text("x,y,z\ndonor,donor,donor\n")
        self.assertEqual(self.rows(), original)
        right.write_text("x,y,z\nlimited,donor,donor\n")
        with self.assertRaisesRegex(ValueError, "Mismatched scalar"):
            self.rows()
        left.unlink()
        with self.assertRaisesRegex(ValueError, "Mismatched scalar"):
            self.rows()
        left.write_text(right.read_text())
        self.assertEqual(
            self.rows(), [dict(row, scalar_x="limited") for row in original]
        )
        audited = list(inlet.compare(self.ref, self.donor.parent.parent, 10))
        self.assertEqual([row["scalar_x"] for row in audited], ["limited"] * 4)

    def test_rejects_malformed_or_unsupported_scalar_transport(self):
        path = self.donor / "scalar_transport.csv"
        for raw in (
            "",
            "x,y,z\n",
            "x,z,y\ndonor,donor,donor\n",
            "x,y,z\ndonor,donor\n",
            "x,y,z\ndonor,donor,donor,donor\n",
            "x,y,z\ndonor,donor,donor\ndonor,donor,donor\n",
            "x,y,z\ncentered,donor,donor\n",
            "x,y,z\nlimited,limited,donor\n",
            "x,y,z\ndonor,donor,limited\n",
        ):
            with self.subTest(raw=raw):
                path.write_text(raw)
                with self.assertRaisesRegex(ValueError, "scalar_transport.csv"):
                    self.rows()

    def test_seeded_energy_and_prefix_dt_match(self):
        fixture(self.donor, "donor", amplitude=0.01)
        fixture(self.limited, "limited", amplitude=0.01, change_dt=True)
        first, last = self.rows()
        self.assertEqual(first["disturbance_m_s"], 0.01)
        self.assertEqual(first["donor_steps"], first["limited_steps"])
        self.assertEqual(first["window_dt_match"], 0)
        self.assertEqual(last["window_dt_match"], 1)
        self.assertEqual(first["dt_history"], "adaptive")
        self.assertEqual(last["dt_history"], "adaptive")
        self.assertEqual(first["limited_retries"], 1)
        self.assertEqual(last["limited_retries"], 0)
        self.assertEqual(first["donor_advection_loss_j"], 15)
        self.assertEqual(first["limited_advection_loss_j"], 13.75)
        self.assertAlmostEqual(first["limited_wake_rms_m_s"], math.sqrt(385 / 40))

    def test_rejects_incompatible_seed_and_incomplete_window(self):
        (self.donor / "transport.csv").unlink()
        fixture(self.limited, "limited", amplitude=0.01)
        with self.assertRaisesRegex(ValueError, "Mismatched disturbance"):
            self.rows()
        for directory, mode in [(self.donor, "donor"), (self.limited, "limited")]:
            fixture(directory, mode, samples=19)
        with self.assertRaisesRegex(ValueError, "whole number"):
            self.rows()

    def test_rejects_unpaired_controls_and_corrupted_logs(self):
        for name, index, col, value, error in [
            ("metadata", 1, 2, 0.25, "Mismatched case"),
            ("metadata", 1, 3, 10, "Mismatched case"),
            ("metadata", 1, 5, 2, "Mismatched case"),
            ("inlet", 4, 3, 0.9, "Mismatched inlet"),
            ("inlet", 4, 4, -0.1, "Mismatched inlet"),
            ("budgets", 2, 0, 3, "budget clock"),
            ("budgets", 2, 1, 0.6, "budget clock"),
            ("budgets", 2, 2, 0.2, "budget clock"),
            ("budgets", 2, 3, 0, "budget clock"),
            ("budgets", 2, 5, 1.1, "section balance"),
            ("budgets", 2, 7, 7, "section balance"),
            ("budgets", 2, 12, "inf", "Nonfinite"),
            ("transport", 1, 2, "donor", "mode or clock"),
            ("transport", 1, 4, 1, "totals or wake"),
            ("transport", 4, 3, 0.1, "Changing disturbance"),
            ("transport", 4, 0, 5, "mode or clock"),
            ("transport", 4, 16, 0.7, "totals or wake"),
            ("walls", -1, 0, 42, "Invalid wall"),
            ("profiles", -1, 4, 1, "Invalid profile"),
        ]:
            with self.subTest(file=name, index=index, column=col):
                file = self.limited / f"{name}.csv"
                raw = file.read_text()
                rows = list(csv.reader(io.StringIO(raw)))
                rows[index][col] = value
                write(file, ",".join(rows[0]), rows[1:])
                try:
                    with self.assertRaisesRegex(ValueError, error):
                        self.rows()
                finally:
                    file.write_text(raw)

    def test_rejects_truncated_extra_or_untagged_limited_data(self):
        for name in ("budgets", "transport"):
            file = self.limited / f"{name}.csv"
            raw = file.read_text()
            file.write_text("".join(raw.splitlines(keepends=True)[:-1]))
            with self.assertRaisesRegex(ValueError, "Missing or malformed"):
                self.rows()
            file.write_text(raw + "extra\n")
            with self.assertRaisesRegex(ValueError, "Extra budget or transport"):
                self.rows()
            file.write_text(raw)
        (self.limited / "transport.csv").unlink()
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err), self.assertRaises(SystemExit):
            self.cli("base")
        self.assertEqual(out.getvalue(), "")
        self.assertIn("transport.csv", err.getvalue())


if __name__ == "__main__":
    unittest.main()
