"""Clock, mesh, span and physical comparison contracts for the wake study."""

import csv
import math
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import graded_growth_study as study
import test_graded_growth_compare as fixture


def rows(case):
    return [
        dict(
            case=case.name,
            mode=case.mode,
            x_per_h=case.x,
            height=case.height,
            ny=case.height + 64,
            nz=case.nz,
            disturbance_m_s=case.seed / 100,
            inlet_amplitude=case.amplitude / 100,
            vortex_amplitude_m_s=0.05 if case.vortex_hz is not None else 0,
            vortex_frequency_hz=case.vortex_hz or 0,
            scalar_x="donor",
            downstream_h=14,
            dt_max=1 / 32,
            span_h=1,
            samples=120,
            clock_sha256=study.clock_digest(case.half),
            retries=0,
            end_s=t,
            x=x,
        )
        for t in (40, 80, 120)
        for x in study.growth.STATIONS
    ]


class Study(unittest.TestCase):
    def test_separate_one_factor_changes(self):
        runs = list(study.scenarios())
        self.assertEqual(len(set(r.name for r in runs)), 19)
        self.assertEqual(sum(r.half for r in runs), 8)
        self.assertEqual(sum(r.nz > 1 for r in runs), 7)
        for r in runs:
            cmd = r.command(Path("work"), "solver")
            self.assertEqual(
                cmd[3:9], [str(r.x), "14", "0.03125", "120", str(r.nz), "1"]
            )
            self.assertEqual(cmd[9:12], [r.mode, str(r.seed / 100), "--growth"])
            self.assertEqual(cmd[-2:], ["--clock", "work/" + r.clock])
            options = ["--inlet-mode", str(r.amplitude / 100)] if r.amplitude else []
            if r.vortex_hz is not None:
                options = ["--inlet-vortex", "0.05", str(r.vortex_hz)]
            self.assertEqual(cmd[12:-2], options)
            if r.half:
                self.assertEqual((r.nz, r.amplitude, r.seed), (1, 0, 0))
            if r.nz > 1:
                self.assertEqual((r.x, r.height, r.mode), (4, 20, "limited"))
        self.assertEqual(len(list(study.schedule(False))), 6480)
        self.assertEqual(len(list(study.schedule(True))), 12960)
        self.assertNotEqual(study.clock_digest(False), study.clock_digest(True))

    def test_reject_case_substitution_and_incomplete_station_sets(self):
        run = next(study.scenarios())
        result = rows(run)
        study.check_run(run, result)
        for change in (
            dict(mode="donor"),
            dict(inlet_amplitude=0),
            dict(clock_sha256=study.clock_digest(True)),
            dict(nz=4),
            dict(height=8),
            dict(retries=1),
            dict(vortex_frequency_hz=0.25),
            dict(vortex_amplitude_m_s=0.05),
            dict(case="other"),
        ):
            altered = result[:-1] + [dict(result[-1], **change)]
            with self.assertRaises(ValueError):
                study.check_run(run, altered)
        for invalid in [result[:-1], result[1:] + result[:1], result * 2]:
            with self.assertRaises(ValueError):
                study.check_run(run, invalid)

    def test_driven_and_steady_vortices_are_distinct_from_no_drive(self):
        for hz in (0.0, 0.25):
            case = study.Scenario("limited", 4, 20, nz=4, vortex_hz=hz)
            summary = rows(case)
            study.check_run(case, summary)
            for key in ("vortex_frequency_hz", "vortex_amplitude_m_s"):
                old = summary[-1].pop(key)
                with self.assertRaisesRegex(ValueError, key):
                    study.check_run(case, summary)
                summary[-1][key] = old
            summary[-1]["vortex_amplitude_m_s"] = 0
            with self.assertRaises(ValueError):
                study.check_run(case, summary)

    def test_separate_time_varying_and_fixed_span_stress(self):
        # A=1, B=2 and nu_t=.01 yield (-.01,.02) for the closure.
        # Add (+.015,.005) in resolved temporal fluctuations, so the
        # original normal sign is incompatible and the remainder fits.
        observation = dict(
            normal_pa=0.005,
            shear_pa=0.025,
            a_s_inv=1.0,
            b_s_inv=2.0,
            gradient_rounding_s_inv=0.0001,
            residual_pa=0.015,
            min_residual_pa=0.011,
            max_residual_pa=0.016,
            all_normal_wrong_sign=True,
            all_shear_wrong_sign=False,
        )
        pt = dict(
            plane_time_u2=0.04,
            plane_time_v2=0.01,
            plane_time_uv=-0.005,
            stationary_uv=0.4,
            modeled_pa=0.02,
        )
        value = study.stress_comparison(pt, observation)
        self.assertAlmostEqual(value["temporal_normal_pa"], 0.015)
        self.assertAlmostEqual(value["model_plus_time_pa"], 0.025)
        self.assertAlmostEqual(value["remaining_fit_error_pa"], 0.0)
        self.assertIs(value["remaining_normal_wrong_sign"], False)
        self.assertIsNone(study.stress_comparison(pt, None)["remaining_fit_error_pa"])

    def test_stress_ratios_keep_a_fixed_denominator_and_sample_set(self):
        p = dict(
            case="test",
            start_s=0,
            end_s=40,
            measured_u=0.2,
            measured_normal_pa=3,
            measured_shear_pa=4,
            measured_fit_error_pa=3,
            min_stencil_error_pa=2,
            max_stencil_error_pa=4,
            remaining_fit_error_pa=1,
            temporal_normal_pa=-0.5,
            temporal_shear_pa=-0.75,
            all_normal_wrong_sign=True,
            all_shear_wrong_sign=False,
        )
        points = [
            p,
            dict(p, measured_u=0.7),
            dict(p, measured_u=0.9, measured_fit_error_pa=0),
            dict(p, measured_normal_pa=None),
            dict(p, case="second"),
        ]
        total, layer, other, _ = study.fit_statistics(points)
        self.assertEqual(total["normal_sign_conflicts"], 3)
        self.assertEqual(layer["count"], 2)
        self.assertAlmostEqual(total["fit_residual_ratio"], math.sqrt(6) / 5)
        self.assertAlmostEqual(layer["fit_residual_ratio"], 0.6)
        self.assertAlmostEqual(layer["after_temporal_ratio"], 0.2)
        self.assertEqual(layer["max_temporal_shear_pa"], 0.75)
        self.assertEqual(other["case"], "second")
        with self.assertRaises(ValueError):
            list(
                study.fit_statistics(
                    [dict(p, measured_normal_pa=0, measured_shear_pa=0)]
                )
            )

    def test_temporal_rms_uses_each_height_once(self):
        data = [
            dict(
                y=y,
                end_s=40,
                x=0,
                model_plus_time_pa=0.03,
                measured_shear_pa=0.02,
                temporal_shear_pa=0.01,
                stationary_uv=-0.012,
                temporal_normal_pa=0.1,
            )
            for y in study.growth.UPPER
        ]
        row = {"end_s": 40, "x": 0}
        study.aggregate([row], data)
        self.assertAlmostEqual(row["model_plus_time_rmse_pa"], 0.01)
        self.assertAlmostEqual(row["stationary_shear_rms_pa"], 0.012)
        for invalid in [data[:-1], data + data[:1], data[::-1]]:
            with self.assertRaises(ValueError):
                study.aggregate([row], invalid)

    def test_refuse_to_reuse_study_directory(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            with self.assertRaises(FileExistsError):
                study.prepare(root, None)
            with self.assertRaises(FileExistsError):
                study.publish(root, [], [])
            self.assertEqual(list(root.iterdir()), [])

    def test_missing_cfd_profile_is_never_replaced_by_a_neighbor(self):
        curve = [(0.1, 0.1, None, 0.001), (1, 0.5, None, 0.003), (2, 1.0, None, 0.001)]
        case = next(study.scenarios())
        points = [
            dict(
                x=r["x"],
                end_s=r["end_s"],
                y=y,
                modeled_pa=0.003,
                measured_shear_pa=0.003,
                stationary_uv=0.0,
                plane_time_u2=0.0,
                plane_time_v2=0.0,
                plane_time_uv=0.0,
            )
            for r in rows(case)
            for y in (study.growth.UPPER if r["x"] == 0 else study.growth.HEIGHTS)
        ]
        with (
            patch.object(study, "scenarios", return_value=[case]),
            patch.object(
                study.growth, "cfl3d", return_value={x: curve for x in (1, 4, 6)}
            ),
            patch.object(study.anisotropy, "rows", return_value=[]),
        ):
            summaries, samples = study.tables(None, None, [(rows(case), points)])
        self.assertIsNone(summaries[0]["cfl3d_width_h"])
        self.assertIsNotNone(summaries[1]["cfl3d_width_h"])
        self.assertTrue(all(s["cfl3d_lip_v_m_s"] is None for s in summaries))
        self.assertTrue(all(p["cfl3d_u"] is None for p in samples if p["x"] == 1.5))


class VortexRecord(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.run = Path(temp.name) / "vortex"
        fixture.history(self.run, planes=4, changed=True)

    def drive(self, hz=0.25):
        records = []
        with (self.run / "budgets.csv").open() as stream:
            for row in csv.DictReader(stream):
                t, dt = float(row["time"]), float(row["dt"])
                angle = math.tau * hz * (t - dt / 2)
                half = math.pi * hz * dt
                scale = math.sin(half) / half if half else 1
                records.append(
                    [
                        row["step"],
                        t,
                        dt,
                        0.05,
                        hz,
                        math.sin(angle) * scale,
                        math.cos(angle) * scale,
                    ]
                )
        return records

    def check(self, records):
        fixture.write(self.run / "inlet_vortex.csv", fixture.solver.VORTEX, records)
        return fixture.solver.compare(self.run, fixture.reference(), 1)

    def test_driving_settings_are_recorded_at_every_station_and_height(self):
        for hz in (0.25, 0, 1e-8):
            for rows in self.check(self.drive(hz)):
                for point in rows:
                    self.assertEqual(point["vortex_amplitude_m_s"], 0.05)
                    self.assertEqual(point["vortex_frequency_hz"], hz)

    def test_reject_bad_phase_clock_settings_or_length(self):
        history = self.drive()
        for field, value in enumerate([42, 9, 1, 0.03, 0.0, 0.55, math.inf]):
            bad = self.drive()
            bad[1][field] = value
            with self.subTest(field=field), self.assertRaises(ValueError):
                self.check(bad)
        for bad in [history[:-1], history + history[:1], []]:
            with self.assertRaises(ValueError):
                self.check(bad)
        # An internally valid drive with a different accepted schedule.
        changed = self.drive(0)
        for row in changed:
            row[1] /= 2
            row[2] /= 2
        with self.assertRaisesRegex(ValueError, "accepted clock"):
            self.check(changed)


if __name__ == "__main__":
    unittest.main()
