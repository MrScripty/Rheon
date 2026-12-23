"""Analytic profiles, interval impulses and malformed entrance histories."""

import csv
import math
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from plate_entrance import read
from plate_laminar import blasius


_FIELDS = (
    "nx ny height x0 dt_max start time steps dt_min dt_peak div_max "
    "change transport pressure normal shear constrained_shear dual dual_shift "
    "residual closure x_index y_index u v p"
).split()


def _rows():
    # Ten equally spaced columns from 3/8 to 1. The comparison uses i=2..5.
    for sample in (1, 2):
        meta = [
            10,
            8,
            0.032,
            0.375,
            0.25,
            "similarity",
            sample * 0.5,
            2 * sample,
            0.25,
            0.25,
            1e-12,
            0.5,
            1,
            0.125,
            -0.25,
            -0.5,
            -0.0625,
            1.0625,
            0.03125,
            0.125,
            0,
        ]
        for i in range(10):
            x = 0.375 + (i + 0.5) / 16
            step = 0.004 * math.sqrt(25000 / x)
            for j in range(8):
                u = (blasius((j + 1) * step)[0] - blasius(j * step)[0]) / step
                if not 2 <= i <= 5:
                    u = 4
                p = x**2 + j
                yield dict(zip(_FIELDS, meta + [i, j, u, 0, p], strict=True))


class EntranceTest(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.path = Path(tmp.name) / "shifted.csv"
        self.rows = list(_rows())

    def read(self, count=2):
        with self.path.open("w", newline="") as f:
            writer = csv.DictWriter(f, fieldnames=_FIELDS)
            writer.writeheader()
            writer.writerows(self.rows)
        return read(self.path, count)

    def test_shifted_stations_and_sampling_error(self):
        first, last = self.read()
        self.assertEqual(
            (first["case"], first["stations"], last["steps"]), ("shifted", 4, 4)
        )
        self.assertEqual(first["slabs"], 5 + 6 + 6 + 6)
        self.assertLess(first["u_relative_pct"], 1e-10)
        self.assertGreater(first["cf_sampling_pct"], 0)
        self.assertAlmostEqual(first["cf_sampling_pct"], first["cf_relative_pct"])
        self.assertLess(first["cf_bias_pct"], 0)
        self.assertAlmostEqual(first["wall_dpdx_pa_m"], 1.25)
        self.assertAlmostEqual(first["inlet_wall_pa"], (13 / 32) ** 2)
        self.assertAlmostEqual(
            first["inlet_pressure_n_m"], 0.032 * ((13 / 32) ** 2 + 3.5)
        )

    def test_overshoot_above_last_slab_changes_signed_thickness(self):
        for row in self.rows:
            if row["y_index"] == 7:
                row["u"] = 1.25 if row["time"] == 1 else 1
        first, last = self.read()
        self.assertEqual(last["u_overshoot_m_s"], 0.25)
        self.assertEqual(last["u_relative_pct"], first["u_relative_pct"])
        self.assertAlmostEqual(
            last["theta_bias_m"] - first["theta_bias_m"], -0.004 * 1.25 * 0.25
        )

    def test_both_momentum_balances_and_shift(self):
        for row in self.rows:
            if row["time"] == 1:
                row.update(change=0.25, residual=-0.125, dual=0.8125)
        first, last = self.read()
        self.assertEqual(first["residual_fraction"], 0.25)
        self.assertEqual(last["residual_fraction"], -0.25)
        self.assertEqual(first["closure_fraction"], 0)
        self.assertEqual(first["constrained_fraction"], 0.125)
        self.assertEqual(first["dual_shift_fraction"], 0.0625)
        self.assertEqual(first["dual_shift_error_fraction"], 0.0625)

    def test_uniform_profile_against_analytic_momentum_thickness(self):
        for row in self.rows:
            row.update(x0=0, start="plug", u=1)
        first = self.read()[0]
        positions = (0.55, 0.65, 0.75)
        theta = 0.66411467243 * sum(math.sqrt(x / 25000) for x in positions) / 3
        self.assertEqual(first["stations"], 3)
        self.assertAlmostEqual(first["theta_bias_m"], -theta)

    def test_reject_incomplete_samples_and_invalid_fields(self):
        with self.assertRaises(ValueError):
            self.read(count=1)
        last = self.rows.pop()
        with self.assertRaises(ValueError):
            self.read()
        for change in (dict(v="nan"), dict(y_index=5), dict(shear=1)):
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.rows.append(last | change)
                self.read()
            self.rows.pop()

    def test_reject_bad_clocks_config_and_impulse_claims(self):
        original = self.rows
        for changes in (
            dict(steps=2),
            dict(time=1.5),
            dict(dt_min=0.05),
            dict(div_max=0.01),
            dict(closure=0.1),
            dict(residual=0),
            dict(start="plug"),
            dict(x0=0.25),
        ):
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                self.rows = [r if r["time"] == 0.5 else r | changes for r in original]
                self.read()


if __name__ == "__main__":
    unittest.main()
