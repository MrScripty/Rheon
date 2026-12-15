"""Check grouping and independent load reconstruction for cubic plate studies."""
import math
import unittest

import wall_density as density


def fixture():
    # Independent synthetic input with exactly second-order velocity error.
    # Make the endpoint worse with resolution to check the sign of the order.
    initial = 0.2 / 0.375 * (64 / 315)**2
    end = initial * math.exp(-1 / 80)
    impulse = initial - end
    rows = []
    for steps, grids in ((48, [64, 16, 24, 32, 48]), (96, [128, 64, 96])):
        for n in grids:
            i, v, e = -1/n, 1/n**2, n/steps
            before = e - sum(density.final_increment(n, steps)) / end
            rows.append(f"COMPACT {n},1,{steps},{i},{v},0.015625,false,{e},"
                        f"{impulse*(1+i)},{end*(1+e)},0,0,0.01,0.002,{before},{end*(1+before)}")
            rows.append(f"DENSITY {n},1,{steps},{i},{v},{e},{before}")
    return "test plate ... " + "\n".join(rows) + "\ntest result: ok. 2 passed; 0 failed; 0 ignored\n"


class DensityTest(unittest.TestCase):
    def test_order_uses_the_actual_grid_ratio_at_fixed_step(self):
        result = density.compare(density.measurements([fixture()]))
        self.assertEqual(len(result["spatial"]), 6)
        self.assertEqual(len(result["measurements"]), 8)
        for pair in result["spatial"]:
            self.assertAlmostEqual(pair["order"]["impulse_rel"], 1.)
            self.assertAlmostEqual(pair["order"]["velocity_l2_rel"], 2.)
            self.assertAlmostEqual(pair["order"]["end_rel"], -1.)
        self.assertAlmostEqual(result["time_change_at_64"]["end_rel"], -2/3)

    def test_rejects_incomplete_mixed_and_nonfinite_studies(self):
        log = fixture()
        for bad in (log + log, log.replace("ok.", "FAILED."), log.replace("COMPACT 96", "missing"),
                    log.replace("0.015625,false", "0.01,false"), log.replace("false", "true"),
                    log.replace("0.01,0.002", "NaN,0.002"), log.replace("128,1,96", "128,1,48"),
                    log.replace("0.01,0.002", "0.01,-1"), log.replace("0,0,0.01,", "0,1,0.01,")):
            with self.subTest(change=bad[:100]), self.assertRaises(ValueError):
                density.measurements([bad])

    def test_final_source_is_independent_of_the_measured_load(self):
        refined, rest = density.final_increment(64, 48)
        self.assertAlmostEqual(refined, 0.00636979963710203, places=14)
        self.assertAlmostEqual(rest, -1.11886398319e-7, places=14)
        # Perturb the pre-source force and both copies of its error
        # together. Only the independent source prediction can catch this.
        log = fixture().splitlines()
        row, summary = log[0].split(","), log[1].split(",")
        row[-2] = summary[-1] = "0"
        row[-1] = str(density.FINAL_N)
        log[:2] = [",".join(row), ",".join(summary)]
        with self.assertRaisesRegex(ValueError, "final acceleration"):
            density.measurements(["\n".join(log)])

    def test_duplicate_summary_cannot_hide_incorrect_load(self):
        log = fixture()
        for metric in ("impulse_ns", "end_n", "pre_kick_n"):
            row = log.splitlines()[2].split(",")
            row[density.FIELDS.index(metric)] = "0.01"
            with self.subTest(metric=metric), self.assertRaisesRegex(ValueError, "Incorrect"):
                density.measurements([log.replace(log.splitlines()[2], ",".join(row))])
        with self.assertRaisesRegex(ValueError, "Inconsistent"):
            density.measurements([log.replace("DENSITY 64,1,48,-", "DENSITY 64,1,48,")])


if __name__ == "__main__":
    unittest.main()
