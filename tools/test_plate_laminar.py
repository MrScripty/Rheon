"""Blasius normalization and wall-normal slab comparisons."""

import math
import unittest

from plate_compare import Cell, Run, Snapshot
from plate_laminar import blasius, comparison


class LaminarTest(unittest.TestCase):
    def test_normalized_similarity_solution(self):
        f, u, s = blasius(0)
        self.assertEqual((f, u), (0, 0))
        self.assertAlmostEqual(s, 0.332057336215, places=11)
        self.assertAlmostEqual(blasius(2)[1], 0.6297657365, places=9)
        self.assertAlmostEqual(blasius(12)[1], 1.0, places=11)
        self.assertAlmostEqual(12 - blasius(12)[0], 1.7207876575, places=9)
        for bad in (-1, math.nan, 13):
            with self.assertRaises(ValueError):
                blasius(bad)

    def test_slab_mean_and_skin_friction_converge_separately(self):
        errors = []
        for n in (8, 16, 32):
            # An exact slab profile still has wall-gradient sampling error.
            config = dict(nx=4, ny=n, height=0.05, re_l=10000, k_inf=0.0, lid=False)
            stats = dict(
                time=0.5, k_before=0.0, k_after=0.0, produced=0.0, uncapped=0.0
            )
            columns = []
            for i in range(4):
                step = 0.05 / n * math.sqrt(10000 / ((i + 0.5) / 4))
                if i in (0, 3):
                    columns.append((Cell(-1.0, 0.0, 0.0, 1.0, 0.0),) * n)
                    continue
                values = [blasius(j * step)[0] for j in range(n + 1)]
                columns.append(
                    tuple(
                        Cell((b - a) / step, 0.0, 0.0, 1.0, 0.0)
                        for a, b in zip(values[:-1], values[1:], strict=True)
                    )
                )
            run = Run("exact", config, (Snapshot(stats, tuple(columns)),))
            (result,) = comparison(run)
            self.assertEqual(result["stations"], 2)
            self.assertLess(result["u_relative_pct"], 1e-10)
            errors.append(result["cf_relative_pct"])
            for change in (dict(k_inf=0.01), dict(lid=True)):
                with self.assertRaises(ValueError):
                    comparison(run._replace(config=config | change))
        self.assertGreater(errors[-1], 0)
        self.assertLess(errors[-1], errors[0] / 50)


if __name__ == "__main__":
    unittest.main()
