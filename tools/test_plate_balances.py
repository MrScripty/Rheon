"""Manufactured developing-plate histories with independent scalar and X budgets."""

import csv
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from plate_balances import read, rows


def write(path, rows):
    with path.open("w", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=rows[0].keys())
        writer.writeheader()
        writer.writerows(rows)


def layer(j):
    u = j + 1
    return dict(
        nx=4,
        ny=4,
        height=0.5,
        length=2,
        re_l=100,
        dt_max=0.375,
        samples=2,
        mode="profile",
        k_scale=0.5,
        omega_scale=2,
        j=j,
        u=u,
        v_high=-0.01,
        k_initial=u,
        omega_initial=9 - u,
        k_in=0.5 * u,
        omega_in=2 * (9 - u),
    )


def step(i, t, dt):
    # <U k> = 3.75 and <U omega> = 30. Each step exchanges 1% of the
    # domain through pressure backflow, at the outside reservoir values.
    k_in, w_in = 1.875 * dt + 1e-10, 15 * dt + 0.1
    # Signed physical residual reverses between samples. Only the dual
    # ledger includes the prescribed half-cell correction.
    shift = (-0.0064 if t <= 0.5 else 0.0064) * dt
    return dict(
        step=i,
        time=t,
        dt=dt,
        attempts=i,
        div_max=i * 1e-10,
        courant=dt,
        backflow=0.0004,
        work=0.875 * dt,
        molecular=0.25 * dt,
        uncapped=0.625 * dt,
        k_before=2.5 + 0.125 * (t - dt),
        k_after=2.5 + 0.125 * t,
        k_in=k_in,
        k_out=k_in,
        k_wall=-0.125 * dt,
        k_gain=0.5 * dt,
        k_sink=0.25 * dt,
        k_cross=0,
        k_defect=0,
        omega_before=6.5 - (t - dt),
        omega_after=6.5 - t,
        omega_in=w_in,
        omega_out=w_in,
        omega_wall=-0.25 * dt,
        omega_gain=0.5 * dt,
        omega_sink=2 * dt,
        omega_cross=0.75 * dt,
        omega_defect=0,
        change=0.0056 * dt + shift,
        transport=0.01 * dt,
        dual=0.01 * dt + shift,
        pressure=0.005 * dt,
        normal=-0.001 * dt,
        shear=-0.01 * dt,
        constrained=-0.0016 * dt,
        residual=shift + 0.0016 * dt,
        closure=0,
    )


class BalanceTests(unittest.TestCase):
    def setUp(self):
        scratch = TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.case = Path(scratch.name)
        self.layers = list(map(layer, range(4)))
        self.steps = [
            step(1, 0.125, 0.125),
            step(2, 0.5, 0.375),
            step(3, 0.75, 0.25),
            step(4, 1.0, 0.25),
        ]
        write(self.case / "inlet.csv", self.layers)
        write(self.case / "steps.csv", self.steps)

    def test_interval_sums_keep_signs_and_restart_at_each_snapshot(self):
        first, second = read(self.case, expected_samples=2)
        self.assertEqual(first["case"], self.case.name)
        self.assertEqual(first["time"], 0.5)
        self.assertEqual(second["step"], 4)
        self.assertEqual(second["interval_steps"], 2)
        self.assertEqual(second["retries"], 5)
        self.assertEqual(first["dt_min"], 0.125)
        self.assertEqual(first["dt_peak"], 0.375)
        self.assertEqual(first["div_max"], 2e-10)
        self.assertEqual(first["k_after"], second["k_before"])
        self.assertEqual(second["omega_after"], 5.5)
        self.assertEqual(second["omega_cross"], 0.375)
        self.assertEqual(second["k_wall"], -0.0625)
        self.assertEqual(second["work"], 0.4375)
        self.assertAlmostEqual(second["k_in_expected"], 0.9375 + 2e-10)
        self.assertAlmostEqual(second["omega_in_expected"], 7.7)
        self.assertAlmostEqual(first["shear"], -0.005)
        self.assertAlmostEqual(first["constrained"], -0.0008)
        self.assertAlmostEqual(first["constrained_fraction"], 0.16)
        self.assertAlmostEqual(first["dual_shift_fraction"], -0.64)
        self.assertAlmostEqual(first["residual_fraction"], -0.48)
        self.assertAlmostEqual(second["residual_fraction"], 0.80)
        for key in [
            "closure_fraction",
            "work_residual",
            "k_residual",
            "omega_residual",
        ]:
            self.assertAlmostEqual(second[key], 0)

    def test_balanced_but_wrong_inflow_cannot_cancel_between_steps(self):
        for q, error in (("k", 1e-10), ("omega", 0.1)):
            with self.subTest(q=q), self.assertRaisesRegex(ValueError, q + "_in"):
                rows = [r.copy() for r in self.steps]
                for r, delta in zip(rows[:2], (-error, error)):
                    for key in ("_in", "_out"):
                        r[q + key] += delta
                write(self.case / "steps.csv", rows)
                read(self.case)

    def test_recomputed_roundoff_retains_sign(self):
        r = self.steps[0]
        r["change"] -= 1e-16
        r["k_sink"] -= 1e-15
        r["omega_sink"] += 1e-14
        write(self.case / "steps.csv", self.steps)
        first, _ = read(self.case)
        self.assertLess(first["closure_fraction"], 0)
        self.assertLess(first["k_residual"], 0)
        self.assertGreater(first["omega_residual"], 0)

    def test_snapshot_indices_are_integers_and_truncation_is_reported(self):
        path = self.case / "fields.csv"
        path.write_text("i,j,u\n0,1,0.1\n1,0\n")
        parsed = rows(path, ("i", "j", "u"))
        row = next(parsed)
        for key in ("i", "j"):
            self.assertIsInstance(row[key], int)
        with self.assertRaisesRegex(ValueError, "fields.csv:3"):
            next(parsed)

    def test_rejects_invalid_terms_and_false_budgets(self):
        for edit in (
            dict(k_gain=-0.25, k_sink=-0.28125),
            dict(k_gain=0.125, k_sink=0.09375),
            dict(k_cross=0.01),
            dict(omega_wall=0.1),
            dict(k_defect=0.1),
            dict(omega_before=7, omega_after=6.875),
            dict(work=0.08),
            dict(backflow=-0.01),
            dict(pressure=float("nan")),
            dict(residual=0.001),
            dict(closure=0.01),
            dict(dual=0.00025, closure=0.0002),
            dict(constrained=0, change=-0.0003, residual=-0.0008),
            dict(step=2),
            dict(time=0.3),
            dict(dt=0.4, time=0.4),
            dict(courant=0.96),
            dict(attempts=9),
            dict(div_max=1e-6),
        ):
            with self.subTest(edit=edit), self.assertRaises(ValueError):
                write(self.case / "steps.csv", [self.steps[0] | edit, *self.steps[1:]])
                read(self.case)

    def test_incomplete_runs_and_inconsistent_layers(self):
        with self.assertRaises(ValueError):
            read(self.case, expected_samples=1)
        for length in (2, 3):
            write(self.case / "steps.csv", self.steps[:length])
            with self.assertRaises(ValueError):
                read(self.case)
        write(self.case / "steps.csv", self.steps)
        for edit in (dict(j=1), dict(length=1), dict(u=0), dict(omega_in=-1)):
            with self.subTest(edit=edit), self.assertRaises(ValueError):
                write(
                    self.case / "inlet.csv", [self.layers[0] | edit, *self.layers[1:]]
                )
                read(self.case)
