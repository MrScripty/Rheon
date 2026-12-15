"""Independent algebra, record checks and pooling for frozen stress predictions."""

from io import StringIO
import math
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import graded_quadratic_study as study
from graded_quadratic_study import profiles as p


class PlanarTests(unittest.TestCase):
    def test_simple_shear_at_realizability_boundary(self):
        for rate in (-2, 2):
            linear, qcr = p.predict((0, rate, 0, 0), 3, 1)
            self.assertEqual(linear, (0, rate, 1, 4))
            scale = 5 / math.sqrt(34)
            for actual, expected in zip(
                qcr, (1.2 * scale, rate * scale, scale, 4 * scale), strict=True
            ):
                self.assertAlmostEqual(actual, expected)
        self.assertEqual(list(p.predict((0, 1, -1, 0), 0, 1)), [(0, 0, 1, 0)] * 2)

    def test_two_dimensional_dilation_uses_spanwise_eigenvalue(self):
        # E=diag(-2,-2,4), D=-E. The unobserved ww limits both stresses.
        for n, s, scale, work in p.predict((-3, 0, 0, -3), 3, 1):
            self.assertEqual((n, s, scale, work), (0, 0, 0.5, 6))

    def test_native_records_recompute_sst_viscosity_and_tensor(self):
        # k=4 and omega=8. The omega branch supplies nut=0.5.
        values = [4, 8, 0.5, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 2, 0.6, 1, 1, 2]
        self.assertEqual(p.native(values, 4, 1)[:3], (4, 0.5, 2))
        for index in range(len(values)):
            with self.subTest(index=index), self.assertRaises(ValueError):
                bad = values.copy()
                bad[index] += 1
                p.native(bad, 4, 1)
        with self.assertRaises(ValueError):
            p.native(values, -0.1, 0.5)

    def test_column_and_height_interpolation(self):
        levels = {0: [1, 2], 1: [3, 4], 2: [5, 6]}
        centres = [0.1, 0.5, 1.7]
        self.assertEqual(list(p.samples(0.5, centres, levels)), [(0.5, 3), (0.5, 4)])
        samples = list(p.samples(0.2, centres, levels))
        self.assertEqual(samples, [(0.375, 1), (0.375, 2), (0.125, 3), (0.125, 4)])
        for y in (0.0, 2.0):
            with self.assertRaises(ValueError):
                list(p.samples(y, centres, levels))

    def test_accepted_sample_locations_and_velocity_check(self):
        header = p.HEADER + "\n"
        vel = p.graded.PROFILES + "\n"
        for j in range(3):
            y = j + 0.5
            vel += f"32,1,4,{j},{y},{2 * y},0\n"
            for i in (31, 32):
                header += f"32,1,4,{i},{j},{y},0,4,8,0.5,0,2,0,0,0,0,0,0,0,0,1,1,2,0.6,1,1,2\n"

        def probe(stresses, velocities):
            a = p.graded.table(StringIO(stresses), p.HEADER)
            b = p.graded.table(StringIO(velocities), p.graded.PROFILES)
            return p.station(a, b, 32, 1, 4, [0.5, 1.5, 2.5], dict(x_per_h=4, ny=3))

        self.assertEqual(len(probe(header, vel)), 3)
        for bad in [
            header.replace("32,1,4,31", "32,1,4,32", 1),
            header.replace("32,1,4,31", "33,1,4,31", 1),
            header.replace("0.6,1,1", "nan,1,1", 1),
            header.rsplit("\n", 2)[0] + "\n",
        ]:
            with self.assertRaises(ValueError):
                probe(bad, vel)
        with self.assertRaisesRegex(ValueError, "Gradient"):
            probe(header, vel.replace("5.0,0", "4.0,0"))

    def test_holdout_uses_identical_k_and_viscosity_and_ignores_stress_observations(
        self,
    ):
        from collections import defaultdict

        data = (4, 0.5, 2, [0, 1, 1, 2, 0.6, 1, 1, 2])
        values = []
        for observed in (0, 400):
            point = dict(ux=0, uy=-2, vx=0, vy=0, normal_pa=observed, shear_pa=observed)
            result = defaultdict(float)
            for weight in [0.3, 0.7]:
                p.accumulate(point, result, weight, data)
            self.assertAlmostEqual(result["holdout_qcr_n"], 0.6)
            self.assertEqual(result["holdout_qcr_s"], -1)
            self.assertEqual(result["qcr_s"], 1)
            values.append(result)
        self.assertEqual(values[0], values[1])


class StudyTests(unittest.TestCase):
    def test_matrix_and_output_contract(self):
        runs = study.scenarios()
        self.assertEqual(len(set(r.name for r in runs)), 8)
        self.assertTrue(
            all(
                r.nz == 1 and not r.seed and not r.amplitude and r.vortex_hz is None
                for r in runs
            )
        )
        for mode in ("donor", "limited"):
            self.assertEqual(
                {(r.x, r.height, r.half) for r in runs if r.mode == mode},
                {(4, 20, False), (4, 8, False), (4, 20, True), (8, 20, True)},
            )
        with (
            tempfile.TemporaryDirectory() as temp,
            patch.object(study.subprocess, "run") as run,
        ):
            root = Path(temp)
            (root / "logs").mkdir()
            study.launch(root, "binary", runs[0])
            self.assertEqual(
                run.call_args.args[0][-4:-1], ["--growth", "--stresses", "--clock"]
            )
            with self.assertRaises(FileExistsError):
                study.launch(root, "binary", runs[0])
            with self.assertRaises(ValueError):
                study.publish(root, None, [])
            with self.assertRaises(ValueError):
                study.publish(root / "empty", None, [])
            self.assertFalse((root / "empty").exists())

    def test_summary_pools_signed_errors_at_equal_weight(self):
        a = dict(
            case="example", start_s=0, end_s=40, measured_n=3, measured_s=4, applied_s=4
        )
        for prefix in ("", "holdout_"):
            for model in ("linear", "qcr"):
                name = prefix + model
                a[name + "_n"] = 3
                a[name + "_s"] = 4
                a[name + "_limited"] = 0.25
        b = dict(a, linear_n=-3, qcr_s=0)
        summary = study.summarize([a, b], 1.5)
        self.assertAlmostEqual(summary["linear_joint_error"], 6 / math.sqrt(50))
        self.assertAlmostEqual(summary["qcr_joint_error"], 4 / math.sqrt(50))
        self.assertAlmostEqual(summary["linear_n_rmse_pa"], 6 / math.sqrt(2))
        self.assertEqual(summary["holdout_qcr_joint_error"], 0)
        self.assertEqual(summary["holdout_linear_limited_fraction"], 0.25)
        with self.assertRaises(ValueError):
            list(study.summaries([dict(a, x=1.5, y=0.15)]))
        with self.assertRaises(ValueError):
            study.summarize([dict(a, measured_n=0, measured_s=0)], 4)

    def test_station_label_and_holdout_validation(self):
        run = study.scenarios()[0]
        target = dict(x=4, y=0.4, normal_pa=0.01, shear_pa=0.02, holdout=True)
        base = dict(
            x=4,
            y=0.4,
            case=run.name,
            end_s=120,
            modeled_pa=0.03,
            measured_shear_pa=0.02,
        )

        def collect(t, h):
            return list(study.points(run, {(120, 4, 0.4): dict(qcr_s=0.05)}, [t], [h]))

        with (
            patch.object(study, "STATIONS", [4]),
            patch.object(study, "HEIGHTS", [0.4]),
            patch.object(study, "WINDOWS", [120]),
        ):
            [result] = collect(target, base)
            self.assertEqual(result["qcr_s"], 0.05)
            for row in [
                dict(base, x=5),
                dict(base, measured_shear_pa=0.01),
                dict(base, case="other"),
            ]:
                with self.assertRaises(ValueError):
                    collect(target, row)
            with self.assertRaises(ValueError):
                collect(dict(target, holdout=False), base)


if __name__ == "__main__":
    unittest.main()
