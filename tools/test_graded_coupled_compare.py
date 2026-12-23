"""Pressure, velocity, applied stress and clock checks for the coupled study."""

import csv
import math
from pathlib import Path
import tempfile
import unittest

import graded_coupled_compare as coupled
import test_graded_backstep_compare as wall
import test_graded_growth_compare as growth
import test_graded_growth_study as study
import test_graded_transport_compare as transport


class AppliedStress(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.directory = Path(tmp.name) / "trial"
        growth.history(self.directory)
        self.marker = self.directory / "coupled.csv"
        self.marker.touch()
        # The energy validator owns the marker contents. Here the checked
        # history must align with every budget, including unsampled steps.
        self.clock = [
            dict(step=i + 1, time=t, dt=dt)
            for i, (t, dt) in enumerate(
                [
                    (0.25, 0.25),
                    (0.5, 0.25),
                    (1, 0.5),
                    (1.25, 0.25),
                    (1.5, 0.25),
                    (2, 0.5),
                ]
            )
        ]

    def read(self, clock):
        return coupled.profiles.compare(
            self.directory, growth.reference(), 2, coupled_steps=clock
        )

    def correct(self, *, fault=None):
        for name in ("shear.csv", "growth_shear.csv"):
            path = self.directory / name
            with path.open(newline="") as stream:
                header, *rows = csv.reader(stream)
            for row in rows:
                # Vary the correction with time and X. Its average is
                # -2 mPa at the lip, +2 mPa at x/H = 4.
                delta = (float(row[2]) - 2 + (1 if row[1] == "1" else -1)) / 1000
                for key in ("modeled_pa", "total_pa"):
                    index = header.index(key)
                    row[index] = float(row[index]) + delta
            if fault and name == "growth_shear.csv":
                key, value = fault
                rows[0][header.index(key)] = value
            wall.write(path, ",".join(header), rows)

    def test_use_signed_applied_stress_before_interpolating_and_pooling(self):
        self.correct()
        stations, points = self.read(self.clock)
        self.assertEqual(len(stations), 10)
        scores = coupled.pooled(points)
        self.assertEqual((scores["growth_count"], scores["matched_count"]), (179, 119))
        self.assertAlmostEqual(scores["growth_u_rmse"], 0)
        self.assertAlmostEqual(scores["growth_v_rmse"], 0)
        for pt in points:
            x = pt["x"]
            expected = 0.003 * (pt["y"] + x - 1.5) + (x - 2) / 1000
            self.assertAlmostEqual(pt["modeled_pa"], expected)
            self.assertAlmostEqual(pt["combined_shear_pa"], expected + 2)
        subset = (1.5, 2, 2.5, 3, 4, 5, 5.5)
        matched = sum((x - 2) ** 2 for x in subset)
        self.assertAlmostEqual(
            scores["matched_shear_rmse_pa"], math.sqrt(matched / 7) / 1000
        )
        full = 8 * 4 + 19 * (matched + 1 + 16)
        self.assertAlmostEqual(
            scores["growth_shear_rmse_pa"], math.sqrt(full / 179) / 1000
        )

    def test_linear_history_still_requires_linear_shear(self):
        self.correct()
        self.marker.unlink()
        with self.assertRaisesRegex(ValueError, "Invalid single-plane modeled shear"):
            self.read(None)

    def test_coupled_shear_still_checks_total_and_finiteness(self):
        self.correct(fault=("total_pa", 5))
        with self.assertRaisesRegex(ValueError, "Invalid shear balance"):
            self.read(self.clock)
        growth.history(self.directory)
        self.correct(fault=("modeled_pa", "nan"))
        with self.assertRaisesRegex(ValueError, "Nonfinite field"):
            self.read(self.clock)

    def test_matching_every_interval_is_required(self):
        changed = self.clock.copy()
        changed[0] = dict(step=1, time=0.125, dt=0.125)
        changed[1] = dict(step=2, time=0.5, dt=0.375)
        for clock, message in [
            (changed, "Mismatched coupled clock at step 1"),
            (self.clock[:-1], "Mismatched coupled clock at step 6"),
            (self.clock * 2, "Extra coupled steps"),
            (None, "Coupled histories require"),
        ]:
            with (
                self.subTest(message=message),
                self.assertRaisesRegex(ValueError, message),
            ):
                self.read(clock)
        self.marker.unlink()
        with self.assertRaisesRegex(ValueError, "Coupled histories require"):
            self.read(self.clock)


class RunControls(unittest.TestCase):
    def test_history_identified_from_controls_and_clock(self):
        for run in coupled.study.scenarios():
            rows = study.rows(run)
            for row in rows:
                row["case"] = "arbitrary directory"
            self.assertEqual(coupled.scenario(rows), run)
        rows[-1]["scalar_x"] = "limited"
        with self.assertRaisesRegex(ValueError, "Unexpected scalar_x"):
            coupled.scenario(rows)
        rows[0]["clock_sha256"] = "0" * 64
        with self.assertRaisesRegex(
            ValueError, "Unrecognized growth case or accepted clock"
        ):
            coupled.scenario(rows[:-1] + study.rows(run)[-1:])

    def test_different_clock_or_momentum_fails_even_for_valid_cases(self):
        def first(mode, half):
            return study.rows(coupled.study.Scenario(mode, 4, 20, half))[0]

        base = first("limited", False)
        with self.assertRaisesRegex(ValueError, "Mismatched accepted time histories"):
            coupled.check_pair(base, first("limited", True))
        with self.assertRaisesRegex(ValueError, "Mismatched growth scenarios"):
            coupled.check_pair(base, first("donor", False))

    def test_wall_and_velocity_means_use_three_independent_windows(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "linear"
            transport.fixture(path, "donor", samples=120)
            case = coupled.graded.metadata(path)
            y = coupled.graded.centres(case)
            results = list(coupled.wall_windows(case, wall.reference(), y))
        self.assertEqual(
            [(step, t) for step, t, _ in results], [(120, 40), (240, 80), (360, 120)]
        )
        for (_, _, scores), x in zip(results, [4.75, 5, 5], strict=True):
            self.assertAlmostEqual(scores["reattachment"], x)
            self.assertAlmostEqual(scores["reattachment_error"], x - 6.26)
            self.assertAlmostEqual(scores["bottom_cp_rms"], 3 / math.sqrt(5))
            self.assertAlmostEqual(scores["top_cp_rms"], math.sqrt(2))
            self.assertAlmostEqual(scores["u_rms"], math.sqrt((1 + 16 + 36 + 100) / 4))
            self.assertAlmostEqual(scores["v_rms"], 0)


if __name__ == "__main__":
    unittest.main()
