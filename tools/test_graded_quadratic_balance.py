"""Force, work, clock and limiting checks for the frozen correction."""

import tempfile
import unittest
from pathlib import Path

import graded_quadratic_balance as audit
from test_graded_transport_compare import fixture, EDGES, write


class ForceWork(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.run = Path(tmp.name)
        fixture(self.run, "limited", samples=2)
        cells = 5 * (36 * (len(EDGES) - 1) - 8 * 3)
        self.sample = dict(
            zip(
                audit.HEADER.split(","),
                [
                    3,
                    1,
                    cells,
                    2,
                    0.5,
                    1,
                    2,
                    -1,
                    -2,
                    0,
                    0,
                    1,
                    -2,
                    1,
                    10,
                    1.0,
                    -0.75,
                    0.25,
                    2.0,
                ],
                strict=True,
            )
        )
        self.last = dict(
            self.sample,
            step=6,
            time=2,
            limited_cells=0,
            min_scale=1,
            free_work_w=0.75,
            relief_w=0,
        )

    def check(self, *rows):
        write(
            self.run / "quadratic_balance.csv",
            audit.HEADER,
            [list(r.values()) for r in rows],
        )
        return list(audit.history(self.run))

    def test_reactions_and_reduction_complete_the_balance(self):
        first, last = self.check(self.sample, self.last)
        self.assertEqual(first["max_axis_defect_n"], 0)
        self.assertEqual(first["work_defect_w"], 0)
        self.assertEqual(last["work_defect_w"], 0)
        self.assertNotEqual(first["free_work_w"], first["relief_w"])

    def test_reject_missing_work_reaction_or_invalid_bounds(self):
        changes = dict(
            fixed_work_w=0,
            free_work_w=0,
            relief_w=-0.5,
            wall_y_n=0,
            fixed_x_n=0,
            free_z_n=1,
            force_l1_n=9,
            power_l1_w=1,
            limited_cells=0.5,
            min_scale=1,
            cells=0,
            time=2,
            step=2,
            wall_z_n=float("inf"),
        )
        for k, v in changes.items():
            with self.subTest(k=k), self.assertRaises(ValueError):
                self.check(dict(self.sample, **{k: v}), self.last)
        for rows in [
            (self.sample,),
            (self.sample, self.last, self.last),
            (self.last, self.sample),
        ]:
            with self.assertRaises(ValueError):
                self.check(*rows)
        with self.assertRaises(ValueError):
            self.check(self.sample, dict(self.last, relief_w=0.25, free_work_w=1))


if __name__ == "__main__":
    unittest.main()
