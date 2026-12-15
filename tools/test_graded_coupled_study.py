"""Check paired case selection and command replay."""

from pathlib import Path
import unittest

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
            self.assertEqual("--stresses" in trial, run.name == paired.BASELINE)
            self.assertEqual(
                trial.index("--qcr2000"),
                trial.index("--growth") + 1 + (run.name == paired.BASELINE),
            )
            trial.remove("--qcr2000")
            self.assertEqual(args[0], [v.replace("qcr2000", "linear") for v in trial])
            self.assertEqual(trial[-2], "--clock")
            self.assertEqual(Path(trial[-1]).name, run.clock)
            self.assertEqual(Path(trial[2]).name, run.name)

    def test_incomplete_matrix_cannot_publish(self):
        with self.assertRaisesRegex(ValueError, "scenario"):
            paired.publish(None, [([], [], [], [], [], [])])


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
