"""Check cross-file agreement and energy change independently of the solver."""

import csv
from pathlib import Path
import tempfile
import unittest

import graded_coupled_energy as energy
from test_graded_transport_compare import EDGES, fixture, write


class WorkChecks(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.run = Path(tmp.name)
        fixture(self.run, "limited", samples=2)
        self.rows = []
        t = 0
        for i, dt in enumerate([0.25, 0.25, 0.5] * 2):
            t += dt
            # Per step advection is +2.208333... J. Supply the remainder
            # with a pressure inlet. Positive and negative skew work are
            # both possible in the finite-time identity.
            skew = 0.125 if i % 2 else -0.125
            row = dict.fromkeys(energy.KEYS, 0)
            row.update(
                step=i + 1,
                time=t,
                dt=dt,
                law="qcr2000",
                cells=5 * (36 * (len(EDGES) - 1) - 8 * 3),
                limited_cells=2,
                min_scale=0.25,
                absolute_work_j=1,
                initial_j=4 + i,
                final_j=5 + i,
                change_j=1,
                advection_j=6.625 / 3,
                predictor_inlet_j=1 - 6.625 / 3 + 2 + skew,
                correction_loss_j=skew,
                bulk_loss_j=2,
                molecular_bulk_loss_j=0.5,
                strain_production=1.5 / 158,
                k_production=1 / 158,
                omega_production=5,
            )
            self.rows.append(row)

    def check(self, rows):
        write(
            self.run / "coupled.csv",
            energy.HEADER,
            ([r[k] for k in energy.KEYS] for r in rows),
        )
        return energy.check(self.run)

    def test_signed_work_and_limiter(self):
        summary = energy.summary(self.check(self.rows))
        self.assertEqual(summary["steps"], 6)
        self.assertEqual(summary["limited_intervals"], 6)
        self.assertEqual(summary["signed_split_loss_j"], 0)
        self.assertEqual(summary["absolute_split_loss_j"], 0.75)
        self.assertEqual(summary["modeled_loss_j"], 9)

    def test_corrupt_work_limiter_or_clock(self):
        for key, bad in (
            ("step", 2),
            ("time", 1.0001),
            ("dt", 0.25),
            ("law", "linear"),
            ("cells", 1),
            ("limited_cells", 0),
            ("min_scale", 1),
            ("frozen_loss_j", 0.1),
            ("absolute_work_j", -1),
            ("initial_j", 6.1),
            ("final_j", 7.1),
            ("change_j", 2),
            ("predictor_inlet_j", 0),
            ("correction_loss_j", 0),
            ("projection_loss_j", -1),
            ("omega_production", "NaN"),
            ("k_production", 2 / 158),
            ("strain_production", 2 / 158),
            ("stress_residual_j", 1e-7),
            ("residual_j", 1e-7),
        ):
            with self.subTest(field=key), self.assertRaises(ValueError):
                rows = self.rows.copy()
                rows[2] = dict(rows[2], **{key: bad})
                self.check(rows)

    def test_missing_duplicate_and_consistently_shifted_samples(self):
        wrong = [
            dict(r, initial_j=r["initial_j"] + 1, final_j=r["final_j"] + 1)
            if i >= 3
            else r
            for i, r in enumerate(self.rows)
        ]
        for rows in (self.rows[:-1], self.rows + self.rows[:1], wrong):
            with self.assertRaises(ValueError):
                self.check(rows)

    def test_wrong_advection_history_with_closed_kinetic_totals(self):
        path = self.run / "transport.csv"
        with path.open(newline="") as f:
            header, *data = csv.reader(f)
        data[1][7] = "7.9"
        write(path, ",".join(header), data)
        with self.assertRaisesRegex(ValueError, "advection work"):
            self.check(self.rows)
