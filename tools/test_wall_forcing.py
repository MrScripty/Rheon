"""Paired wall load, coverage and timing checks without a solver binary."""

import math
import unittest

import test_wall_density
import wall_density as density
import wall_forcing as forcing


def log(lines):
    return "\n".join(lines) + "\ntest result: ok. 1 passed; 0 failed; 0 ignored\n"


def control_log():
    data = []
    for steps, n, _, wet, average in sorted(forcing.NORMAL):
        data.append(f"COMPACT {n},{wet},{steps},0.5,0.01,0.015625,{str(average).lower()},"
                    f"0.25,{1.5*density.IMPULSE_NS},{1.25*density.FINAL_N},0,0,1,1,"
                    f"-0.25,{0.75*density.FINAL_N}")
    return log(data)


def forced_row(control):
    # Improve the endpoint, keep impulse and final kick unchanged, and
    # worsen velocity. A verifier should report each change separately.
    row = dict(control, velocity_l2_rel=2*control["velocity_l2_rel"],
               strip_source_work_j=0.25, strip_reset_work_j=-0.23,
               kick_work_j=0.5, explicit_correction_j=1e-4)
    row["wet_average"] = str(control["wet_average"]).lower()
    for prefix in ("end", "pre_kick"):
        row[prefix + "_n"] -= control["end_rel"]*density.FINAL_N
        row[prefix + "_rel"] -= control["end_rel"]
    return "FORCED " + ",".join(str(row[k]) for k in forcing.FIELDS)


class ForcedPlate(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.cubic = [test_wall_density.fixture()]
        cls.reference = forcing.controls(cls.cubic, control_log())
        cls.data = [forced_row(ctrl) for ctrl in cls.reference.values()]

    def test_reports_regressions_and_signed_work(self):
        report = forcing.compare(self.reference, [log(self.data[::2]), log(self.data[1::2])])
        self.assertEqual(len(report["pairs"]), 26)
        self.assertEqual(report["improved"],
                         {"end_rel": 26, "impulse_rel": 0, "velocity_l2_rel": 0})
        self.assertEqual(len(report["staged_orders"]), 6)
        first = report["pairs"][0]
        self.assertAlmostEqual(first["staged"]["kinetic_change_j"], -1.4799)
        self.assertAlmostEqual(first["jump_difference_n"], 0.)

    def test_rejects_missing_duplicate_and_mismatched_sampling_controls(self):
        depth = control_log()
        for bad in (depth.replace("COMPACT 64", "missing"),
                    depth.replace("true", "false"),
                    depth.replace("0.015625", "0.02"),
                    depth.replace(",0.25,", ",0.35,")):
            with self.assertRaises(ValueError):
                forcing.controls(self.cubic, bad)

    def test_checks_raw_force_and_final_increment_separately(self):
        last = self.data[-1].split(",")
        for key, value in (("strip_source_work_j", 0), ("kick_work_j", math.inf),
                           ("explicit_correction_j", -1), ("work_error_j", 1e-6),
                           ("momentum_error_ns", 1e-7), ("depth_m", 0.02),
                           ("end_n", 0.02), ("impulse_rel", -1), ("lateral", 128),
                           ("wet_average", "yes"), ("pre_kick_n", 5)):
            fields = last.copy()
            fields[forcing.FIELDS.index(key)] = str(value)
            with self.subTest(key=key), self.assertRaises(ValueError):
                forcing.compare(self.reference, [log(self.data[:-1] + [",".join(fields)])])
        # Keep the relative error consistent with the edited raw force.
        last[forcing.FIELDS.index("pre_kick_n")] = str(density.FINAL_N)
        last[forcing.FIELDS.index("pre_kick_rel")] = "0"
        with self.assertRaisesRegex(ValueError, "increment"):
            forcing.compare(self.reference, [log(self.data[:-1] + [",".join(last)])])

    def test_exactly_one_successful_stage_run_per_case(self):
        for bad in (log(self.data[:-1]), log(self.data*2), log(self.data).replace("ok.", "FAILED."),
                    log(self.data).replace("FORCED ", "FORCED 1,")):
            with self.assertRaises(ValueError):
                forcing.compare(self.reference, [bad])


if __name__ == "__main__":
    unittest.main()
