"""Check paired case selection and command replay."""

from pathlib import Path
import unittest
from unittest.mock import patch

import graded_coupled_study as paired


class CoupledStudy(unittest.TestCase):
    def test_pairs_share_forcing_and_every_interval(self):
        cases = paired.scenarios()
        self.assertEqual(len({x.name for x in cases}), 10)
        self.assertEqual(
            {x.name for x in cases if x.nz > 1},
            {"limited_z4_s0_a2", "limited_z4_travel"},
        )
        for run in cases:
            root = Path("paired")
            args = [paired.command(root, "example", run, law) for law in paired.LAWS]
            trial = args[1]
            self.assertNotIn("--qcr2000", args[0])
            self.assertEqual("--regions" in trial, run.nz == 1)
            self.assertEqual("--stresses" in trial, run.name == paired.BASELINE)
            self.assertEqual(
                trial.index("--qcr2000"),
                trial.index("--growth")
                + 1
                + (run.name == paired.BASELINE)
                + (run.nz == 1),
            )
            trial.remove("--qcr2000")
            self.assertEqual(args[0], [v.replace("qcr2000", "linear") for v in trial])
            self.assertEqual(trial[-2], "--clock")
            self.assertEqual(Path(trial[-1]).name, run.clock)
            self.assertEqual(Path(trial[2]).name, run.name)

    def test_incomplete_matrix_cannot_publish(self):
        with self.assertRaisesRegex(ValueError, "scenario"):
            paired.publish(None, [([], [], [], [], [], [], [], [])])

    def test_matching_shear_coverage_and_residuals_across_tables(self):
        run = paired.study.Scenario("limited", 4, 20)
        summaries, estimates, changes = [], [], []
        for end in (40, 80, 120):
            window = dict(case=run.name, start_s=end - 40, end_s=end)
            for x in (*paired.frozen.STATIONS, "all"):
                row = dict(window, x=x, count=119 if x == "all" else 17)
                changes.append(
                    dict(
                        row,
                        linear_rmse_pa=5,
                        coupled_rmse_pa=4,
                        change_pa=-1,
                        quadratic_pa=-2,
                        viscosity_pa=1,
                        du_dy_pa=0,
                        dv_dx_pa=0,
                    )
                )
        for law, rms in (("linear", 5), ("qcr2000", 4)):
            for row in changes:
                estimates.append(dict(row, law=law, applied_s_rmse_pa=rms))
                if row["x"] == "all":
                    summaries.append(dict(row, law=law, matched_shear_rmse_pa=rms))
        paired.check_shear([run], summaries, estimates, changes)
        with self.assertRaisesRegex(ValueError, "shear changes"):
            paired.check_shear([run], summaries, estimates, changes[1:])
        with self.assertRaisesRegex(ValueError, "shear point scores"):
            paired.check_shear([run], summaries, estimates[1:], changes)
        for row, mutation, reason in (
            (changes[0], dict(count=119), "coverage"),
            (changes[1], dict(start_s=1), "interval"),
            (changes[2], dict(du_dy_pa=1), "do not close"),
            (changes[3], dict(change_pa=1), "do not close"),
            (estimates[0], dict(applied_s_rmse_pa=4), "point score"),
            (summaries[-1], dict(matched_shear_rmse_pa=5), "matched shear"),
        ):
            with self.subTest(mutation=mutation), patch.dict(row, mutation):
                with self.assertRaisesRegex(ValueError, reason):
                    paired.check_shear([run], summaries, estimates, changes)


class AppliedShear(unittest.TestCase):
    def test_product_rule_splits_signed_stress_before_averaging(self):
        from graded_coupled_shear import changes

        # S0=2*(1+2), S1=4*(4+1)-5. Change is +9. Reversing the run
        # order must reverse every contribution, including the residual.
        a = (1, 2, 2, 0, 6)
        b = (4, 1, 4, 0, 15)
        self.assertEqual(changes(a, b), (-5, 8, 9, -3))
        self.assertEqual(changes(b, a), (5, -8, -9, 3))
        self.assertEqual(changes(a, a), (0, 0, 0, 0))

    def test_rms_change_is_signed_and_additive(self):
        from graded_coupled_shear import contributions

        result = contributions(
            [(3.0, 1.0, (-3.0, 0.0, 1.0, 0.0)), (-3.0, -1.0, (3.0, 0.0, -1.0, 0.0))]
        )
        self.assertAlmostEqual(result["quadratic_pa"], -3.0)
        self.assertAlmostEqual(result["du_dy_pa"], 1.0)
        self.assertAlmostEqual(result["change_pa"], -2.0)
        zero = contributions([(0.0, 0.0, (1.0, 0.0, -1.0, 0.0))])
        self.assertEqual(zero["change_pa"], 0.0)
        with self.assertRaisesRegex(ValueError, "close"):
            contributions([(3.0, 1.0, (-3.0, 0.0, 0.0, 0.0))])
