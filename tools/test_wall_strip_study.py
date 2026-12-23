"""Checks for the combined Rust and analytical wall study."""

import unittest

from wall_strip_study import check_work, coverage, startup


class Study(unittest.TestCase):
    def test_coverage_includes_both_tangents_and_counts_conflicts(self):
        lines = ["test module::test ... COVER,edge,layers,tangent,candidates,conflicts,"
                 "retained,candidate_m2,conflict_m2,retained_m2,full_m2"]
        for n in (32, 64, 96, 128):
            for layers in (4, 7):
                area = 1/n**2
                for axis, full in zip(("X", "Y", "Z", "ALL"), (.9094, .9094, 1.0208, 2.8396)):
                    scale = 3 if axis == "ALL" else 1
                    unit = scale * area
                    lines.append(f"COVER,{n},{layers},{axis},{3*scale},{scale},{2*scale},"
                                 f"{3*unit},{unit},{2*unit},{full}")
        log = "\n".join(lines)
        self.assertEqual(len(coverage(log)), 33)
        for bad in (log.replace(",3,1,2,", ",3,2,2,"), log + "\n" + lines[1],
                    "\n".join(lines[:-1]), log.replace(".9094", ".91")):
            with self.assertRaises(ValueError):
                coverage(bad)

    def test_work_uses_aligned_intervals_and_signed_update(self):
        measurement = [dict(case="ramp", method="strip", edge=128, wet=.16, split=32, steps=12)]
        header = ("case,method,edge,wet,split,steps,pressure_work_j_m2,dissipation_j_m2,"
                  "damping_j_m2,explicit_correction_j_m2,kinetic_change_j_m2")
        row = "ramp,strip,128,.16,32,12,3,2,0,-.25,.75"
        check_work(measurement, [header, row])
        for bad in (row.replace("-.25", ".25"), row.replace("128", "96"),
                    row.replace("3,2,0", "3,3,-1"), row + ",0", row.replace(".75", "nan")):
            with self.assertRaises(ValueError):
                check_work(measurement, [header, bad])

    def test_both_startup_schedules_match_a_single_case(self):
        control = [dict(wet=.16, parents=6, steps=48, mean_pa=2., endpoint_pa=1.,
                        exact_mean_pa=2., exact_endpoint_pa=1.)]
        log = ("test module::run ... DEPTH 0.16,48,2,1,0.017,0.0008,-0.0178\n"
               "GRADED 0.16,48,2.01,1,0.0178,0.00001,-0.01781\n")
        a, b = startup(log, control)
        self.assertEqual((a["stages"], b["stages"]), (49, 80))
        self.assertAlmostEqual(b["mean_error"], .005)
        self.assertLess(b["damping_ratio"], a["damping_ratio"])
        for bad in (log.replace(",2,1", ",2,.98"), log + log,
                    log.splitlines()[0], log.replace("2.01", "nan")):
            with self.assertRaises(ValueError):
                startup(bad, control)
