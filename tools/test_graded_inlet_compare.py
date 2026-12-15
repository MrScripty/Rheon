"""Long-window field averages, paired controls and complete budget histories."""

from contextlib import redirect_stderr, redirect_stdout
import csv
import io
import math
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import graded_inlet_compare as inlet
import graded_transport_compare as paired
from test_graded_backstep_compare import reference, write
from test_graded_transport_compare import fixture


class InletTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.ref = reference()
        self.donor = self.root / "donor" / "a,b"
        self.limited = self.root / "limited" / "a,b"

    def populate(self, samples=20, change_dt=False):
        fixture(self.donor, "donor", samples=samples, amplitude=0.01)
        fixture(
            self.limited,
            "limited",
            samples=samples,
            amplitude=0.01,
            change_dt=change_dt,
        )

    def cli(self, *args):
        with patch.object(inlet.backstep_reference, "load", return_value=self.ref):
            inlet.main(["ref", str(self.root), *args])

    def rejected(self, *args):
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err), self.assertRaises(SystemExit):
            self.cli(*args)
        self.assertEqual(out.getvalue(), "")
        return err.getvalue()

    def test_default_cli_audits_each_mode_and_interval(self):
        self.populate(80, change_dt=True)
        out = io.StringIO()
        with redirect_stdout(out):
            self.cli()
        rows = list(csv.DictReader(io.StringIO(out.getvalue())))
        self.assertEqual(
            [(r["case"], r["mode"], r["first_time"], r["last_time"]) for r in rows],
            [
                ("a,b", mode, start, end)
                for start, end in (("1", "40"), ("41", "80"))
                for mode in ("donor", "limited")
            ],
        )
        for i, row in enumerate(rows):
            self.assertEqual(row["dt_history"], "adaptive")
            self.assertEqual(int(row["window_dt_match"]), int(i >= 2))
            self.assertEqual(int(row["retries"]), int(i < 2))
            self.assertEqual(int(row["steps"]), 120)
            self.assertEqual(float(row["rate"]), 8)
            self.assertEqual(float(row["disturbance_m_s"]), 0.01)
            self.assertEqual(float(row["div_max"]), 1e-12)
            self.assertEqual(float(row["inlet_error_max_m3_s"]), 0)
            self.assertEqual(float(row["net_rate_max_m3_s"]), 0)
            self.assertEqual(float(row["momentum_cfl_max"]), 0.4)
            self.assertEqual(float(row["scalar_cfl_max"]), 0.5)
            self.assertEqual(float(row["dt_min"]), 0.25)
            self.assertEqual(float(row["dt_peak"]), 0.5)
            self.assertEqual(float(row["advection_loss_j"]), 55 if i % 2 else 60)
            times = range(int(row["first_time"]), int(row["last_time"]) + 1)
            wake = math.sqrt(sum((0.5 * t) ** 2 for t in times) / 40)
            self.assertAlmostEqual(float(row["wake_rms_m_s"]), wake)
            self.assertAlmostEqual(
                float(row["reattachment"]), (4.75 if i < 2 else 5) + 0.125 * (i % 2)
            )

    def test_mean_fields_before_crossing_and_rms(self):
        self.populate()
        # Equal-duration phases have opposite velocity errors and different
        # shear slopes. Averaging the phase scores would give V RMS 1 and x=6.
        for name in ("profiles", "walls"):
            path = self.donor / f"{name}.csv"
            header, *records = csv.reader(io.StringIO(path.read_text()))
            for row in records:
                early = int(row[1]) <= 10
                if name == "profiles":
                    row[6] = (
                        3 * float(row[4]) - 2 * float(row[2]) + (1 if early else -1)
                    )
                else:
                    x = float(row[3])
                    row[6] = (x - 4) / 2 if early else 3 * (x - 8) / 2
            write(path, ",".join(header), records)
        donor, _ = inlet.compare(self.ref, self.root, 20)
        self.assertAlmostEqual(donor["reattachment"], 7)
        self.assertAlmostEqual(donor["v_rms"], 0)
        self.assertAlmostEqual(donor["u_rms"], math.sqrt((1 + 16 + 36 + 100) / 4))
        out = io.StringIO()
        with redirect_stdout(out):
            self.cli("--window", "10")
        rows = list(csv.DictReader(io.StringIO(out.getvalue())))
        self.assertEqual(len(rows), 4)
        old = list(paired.pair(self.ref, self.donor, self.limited))
        self.assertEqual(len(old), 2)
        for i, row in enumerate(rows):
            previous = old[i // 2]
            prefix = row["mode"] + "_"
            self.assertNotIn("rate", previous)
            self.assertNotIn(prefix + "dt_peak", previous)
            for name, value in previous.items():
                if name.startswith(prefix) or not name.startswith(
                    ("donor_", "limited_")
                ):
                    self.assertEqual(
                        row[name.removeprefix(prefix)],
                        "" if value is None else str(value),
                    )

    def test_invalid_window_and_missing_pairs(self):
        self.populate()
        for size in ("0", "-2", "1.5", "7", "21", "nan"):
            with self.subTest(size=size):
                self.assertIn("window", self.rejected("--window", size))
        for size in (True, None, 1.0):
            with self.assertRaisesRegex(ValueError, "positive integer"):
                list(inlet.compare(self.ref, self.root, size))
        self.limited.rename(self.limited.parent / "wrong")
        self.assertIn("Unpaired", self.rejected("--window", "10"))

    def test_budget_peaks_include_first_substep_and_reset_each_window(self):
        self.populate(samples=6)
        path = self.donor / "budgets.csv"
        header, *records = csv.reader(io.StringIO(path.read_text()))
        error = 2**-34
        records[0][4:] = [1e-8, 0.6, 0.7, 8 - error, 8, error, 1e-14, 2e-12, -3e-15]
        write(path, ",".join(header), records)
        first, other, last, _ = inlet.compare(self.ref, self.root, 3)
        self.assertEqual(first["div_max"], 1e-8)
        self.assertEqual(first["inlet_error_max_m3_s"], error)
        self.assertEqual(first["net_rate_max_m3_s"], error)
        self.assertEqual(first["k_defect_max"], 1e-14)
        self.assertEqual(first["omega_defect_max"], 2e-12)
        self.assertEqual(first["work_residual_max"], 1e-14)
        for row in (other, last):
            self.assertEqual(row["div_max"], 1e-12)
            self.assertEqual(row["net_rate_max_m3_s"], 0)
            self.assertEqual(row["k_defect_max"], 0)

    def test_no_partial_output_for_missing_donor_or_corrupt_final_case(self):
        self.populate()
        (self.donor / "transport.csv").unlink()
        self.assertIn("transport.csv", self.rejected("--window", "10"))
        self.populate()
        for mode in ("donor", "limited"):
            fixture(self.root / mode / "z", mode)
        path = self.root / "limited" / "z" / "budgets.csv"
        header, *records = csv.reader(io.StringIO(path.read_text()))
        write(path, ",".join(header), records[:-1])
        self.assertIn("Missing or malformed", self.rejected("--window", "10"))
        # Matching incoming and outgoing values still violate the imposed flux.
        records[-1][7:9] = [7, 7]
        write(path, ",".join(header), records)
        self.assertIn("section balance", self.rejected("--window", "10"))


if __name__ == "__main__":
    unittest.main()
