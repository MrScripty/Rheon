"""Paired pressure histories with known impulse, work and changing load signs."""

import csv
import io
import math
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import slab_pressure as slab
from test_bracket_moment import paired_faces


def history(mode="span", steps=8, n=32, passes=2, backend="cpu-mg"):
    faces, volume, ends, area = paired_faces(n, True)
    rows = []
    dt = .016 / steps
    time = 0.
    for step in range(1, steps+1):
        time += dt
        # The pressure and viscous differences have opposite signs.
        # Alternate directions to distinguish signed, RMS and peak loads.
        sign = 1. if step % 2 else -1.
        extra = -4e-8 if mode in ("span", "matched") else 0.
        transfer = mode != "slope"
        # The mean work is 3e-8 J, the unresolved subface work is -1e-8 J.
        # The returned work cancels the trace only in the paired metric.
        stored = {"slope": 7e-8, "cycle": 9e-8, "span": 5e-8, "matched": 6e-8}[mode]
        rows.append(dict(
            backend=backend, fine_n=n, passes=passes, gx_m_s2=-1., mode=mode,
            step=step, time_s=time, dt_s=dt,
            uniform_pressure_x_n=-.5, uniform_viscous_x_n=.125, uniform_drag_x_n=-.375,
            pressure_x_n=-.5+sign/8, viscous_x_n=.125-sign/32, drag_x_n=-.375+sign*3/32,
            interior_faces=faces, interior_volume_m3=volume,
            interior_rms_m_s=.01, interior_max_m_s=.02,
            interface_faces=ends, interface_area_m2=area,
            interface_rms_m_s=.005, interface_max_m_s=.007,
            uniform_step_s=.25, nested_step_s=.5,
            mean_max_m_s=.002, mean_rms_m_s=.001, subface_max_m_s=.004, subface_rms_m_s=.003,
            target_x_ns=-.0003, applied_x_ns=-.0003-sign*1e-5, residual_x_ns=sign*1e-5,
            mean_work_j=3e-8, subface_applied_j=-2e-8, subface_residual_j=-1e-8,
            trace_j=5e-8, returned_j=5e-8 if transfer else 0., staggered_j=-2e-8 if transfer else 0.,
            extra_j=extra, stored_residual_j=stored, paired_residual_j=2e-8 if transfer else stored,
            flux_error_m3_s=1e-20, divergence_s_inv=1e-11,
            mean_delta_rms_m_s=.003, variation_delta_rms_m_s=.004,
        ))
        if mode == "matched":
            # Starting from span, -1e-8 J of stored work increases the
            # stored residual. The paired target misses by -5e-8 J.
            rows[-1].update(paired_residual_j=-3e-8, mass_stored_j=-1e-8,
                            mass_paired_j=3e-8, mass_target_j=-2e-8,
                            mass_max_m_s=.001*step, mass_net_ns=1e-12/step)
    return rows


class SlabPressureTests(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)

    def write(self, rows, name="study.csv"):
        path = self.root / name
        with path.open("w", newline="") as handle:
            writer = csv.DictWriter(handle, fieldnames=rows[0].keys())
            writer.writeheader()
            writer.writerows(rows)
        return path

    def test_independent_geometry_and_cumulative_clocks(self):
        for i, n in enumerate(range(32, 129, 16)):
            steps = (8, 16, 32, 64)[i % 4]
            rows = history(steps=steps, n=n, passes=32, backend="cuda-mg")
            actual = slab.load(self.write(rows))
            self.assertEqual(actual, rows)
            for key, value in rows[0].items():
                self.assertIs(type(actual[0][key]), type(value))

    def test_cli_sums_signed_load_differences_and_residual_rates(self):
        methods = ("span", "matched", "slope", "cycle")
        paths = [self.write(history(m, 16, passes=i+1), m+".csv") for i, m in enumerate(methods)]
        output = io.StringIO()
        with patch("sys.argv", ["slab_pressure", *map(str, paths)]), patch("sys.stdout", output):
            slab.main()
        results = list(csv.DictReader(io.StringIO(output.getvalue())))
        self.assertEqual([r["mode"] for r in results], list(methods))
        for r in results:
            self.assertEqual(int(r["steps"]), 16)
            matched = r["mode"] == "matched"
            for k, expected in dict(
                sum_target_x_ns=-.0048, sum_applied_x_ns=-.0048,
                sum_residual_x_ns=0., sum_abs_residual_x_ns=.00016,
                sum_stored_residual_j={"span": 8e-7, "cycle": 1.44e-6,
                                       "slope": 1.12e-6, "matched": 9.6e-7}[r["mode"]],
                sum_paired_residual_j={"slope": 1.12e-6, "matched": -4.8e-7}.get(r["mode"], 3.2e-7),
                sum_extra_j=-6.4e-7 if r["mode"] in ("span", "matched") else 0.,
                sum_mass_stored_j=-1.6e-7 if matched else 0.,
                sum_mass_paired_j=4.8e-7 if matched else 0.,
                sum_mass_target_j=-3.2e-7 if matched else 0.,
                peak_mass_max_m_s=.016 if matched else 0.,
                peak_mass_net_ns=1e-12 if matched else 0.,
                peak_mean_rms_m_s2=1., peak_subface_rms_m_s2=3., final_variation_delta_rms_m_s=.004,
                peak_abs_delta_viscous_x_n=1/32, rms_delta_drag_x_n=3/32, final_delta_drag_x_n=-3/32,
                nested_drag_x_ns=-.006, uniform_drag_x_ns=-.006, delta_drag_x_ns=0.,
                uniform_elapsed_s=4., nested_elapsed_s=8.,
            ).items():
                with self.subTest(method=r["mode"], key=k):
                    self.assertAlmostEqual(float(r[k]), expected, places=15)

    def test_pressure_mass_columns_are_exclusive_to_matched(self):
        rows = history("matched")
        self.assertEqual(slab.load(self.write(rows)), rows)
        for mode, wrong_mode in (("matched", "span"), ("span", "matched")):
            changed = history(mode)
            for row in changed:
                row["mode"] = wrong_mode
            with self.subTest(mode=mode), self.assertRaisesRegex(ValueError, "mass columns"):
                slab.load(self.write(changed))
        for row in rows:
            del row["mass_net_ns"]
        with self.assertRaisesRegex(ValueError, "CSV header"):
            slab.load(self.write(rows))

    def test_inconsistent_controls_geometry_and_norms(self):
        for index, change, reason in [
            (0, dict(mode="zero-mean"), "backend or method"),
            (0, dict(backend="cuda"), "backend or method"),
            (0, dict(fine_n=40), "Invalid fine_n"),
            (0, dict(passes=0), "Invalid fine_n or passes"),
            (1, dict(passes=33), "Invalid fine_n or passes"),
            (1, dict(passes=3), "Changed method, controls"),
            (1, dict(mode="cycle"), "Changed method, controls"),
            (1, dict(step=4), "schedule or step"),
            (0, dict(dt_s=.0015), "schedule or step"),
            (1, dict(time_s=.003), "clock"),
            (0, dict(interior_volume_m3=2.), "Incorrect bracket interior_volume"),
            (0, dict(interface_faces=2048.5), "integer for interface_faces"),
            (0, dict(interface_area_m2=1.), "Incorrect bracket interface_area"),
            (1, dict(interface_faces=2000), "Changed method, controls or geometry"),
            (0, dict(uniform_step_s=-.1), "positive elapsed"),
            (0, dict(uniform_drag_x_n=.3), "Inconsistent uniform_drag"),
            (0, dict(drag_x_n=.3), "Inconsistent drag"),
            (0, dict(divergence_s_inv=1.1e-8), "divergence"),
            (0, dict(flux_error_m3_s=-1e-14), "flux error"),
            (0, dict(mean_max_m_s=0.), "mean RMS"),
            (0, dict(subface_rms_m_s=-1.), "subface RMS"),
            (0, dict(interface_max_m_s=1.), "Impossible interface peak"),
            (0, dict(interior_rms_m_s=.03), "interior RMS"),
            (0, dict(mean_delta_rms_m_s=-.003), "decomposition"),
            (0, dict(variation_delta_rms_m_s=.003), "decomposition"),
            (0, dict(returned_j=math.inf), "Nonfinite returned_j"),
            (0, dict(mean_work_j="1_0"), "Malformed mean_work_j"),
        ]:
            rows = history()
            rows[index].update(change)
            with self.subTest(change=change), self.assertRaisesRegex(ValueError, reason):
                slab.load(self.write(rows))

    def test_impulse_tracks_signed_force_over_each_duration(self):
        for steps in (8, 64):
            rows = history(steps=steps)
            # Add a constant drag offset while retaining alternating shear.
            for row in rows:
                row["pressure_x_n"] -= .25
                row["drag_x_n"] -= .25
            result = slab.audit([self.write(rows)])[0]
            self.assertAlmostEqual(result["delta_drag_x_ns"], -.004)
            self.assertAlmostEqual(result["rms_delta_drag_x_n"], math.hypot(.25, 3/32))
            self.assertAlmostEqual(result["peak_subface_rms_m_s2"], .003*steps/.016)

    def test_budget_errors_are_detected_before_time_summation(self):
        for method, change, reason in [
            ("span", dict(target_x_ns=-.00031), "normal impulse"),
            ("cycle", dict(mean_rms_m_s=.0001), "RMS bound"),
            ("span", dict(extra_j=0.), "extra normal work"),
            ("matched", dict(extra_j=0.), "extra normal work"),
            ("matched", dict(mass_stored_j=1e-8), "stored work"),
            ("matched", dict(mass_paired_j=-3e-8), "paired transfer work"),
            ("matched", dict(mass_target_j=2e-8), "paired transfer work"),
            ("matched", dict(mass_target_j=math.nan), "Nonfinite mass_target"),
            ("matched", dict(mass_max_m_s=math.inf), "Nonfinite mass_max"),
            ("matched", dict(mass_max_m_s=-.001), "Negative mass"),
            ("matched", dict(mass_net_ns=-1e-14), "Negative mass"),
            ("cycle", dict(extra_j=-4e-8), "extra normal work"),
            ("span", dict(mean_work_j=-3e-8), "stored work"),
            ("cycle", dict(stored_residual_j=7e-8), "stored work"),
            ("cycle", dict(returned_j=-5e-8), "returned trace work"),
            ("span", dict(paired_residual_j=5e-8), "paired transfer work"),
            ("slope", dict(returned_j=5e-8), "slope transfer"),
            ("slope", dict(paired_residual_j=0.), "slope transfer"),
        ]:
            rows = history(method)
            rows[0].update(change)
            with self.subTest(method=method, change=change), self.assertRaisesRegex(ValueError, reason):
                slab.load(self.write(rows))

    def test_paired_work_at_convergence_retains_trace_roundoff(self):
        rows = history("cycle", passes=32)
        trace = 2.**-30
        returned = math.nextafter(trace, 0.)
        rows[0].update(mean_work_j=0., subface_residual_j=0., trace_j=trace,
                       returned_j=returned, staggered_j=0., stored_residual_j=trace,
                       paired_residual_j=trace-returned)
        self.assertEqual(slab.load(self.write(rows)), rows)
        # A real defect must be caught even when the transfer check alone
        # cannot distinguish it relative to the larger cancelled terms.
        rows[0]["paired_residual_j"] += trace*1e-11
        with self.assertRaisesRegex(ValueError, "paired residual work"):
            slab.load(self.write(rows))

    def test_changed_uniform_reference_and_incomplete_files_emit_nothing(self):
        first = self.write(history())
        other = history("cycle", passes=3)
        other[1].update(uniform_step_s=1.)
        second = self.write(other, "other.csv")
        self.assertEqual(len(slab.audit([first, second])), 2)
        other[1].update(uniform_pressure_x_n=-.625, uniform_drag_x_n=-.5)
        with self.assertRaisesRegex(ValueError, "Changed matched uniform"):
            slab.audit([first, self.write(other, "other.csv")])
        second = self.write(history()[:-1], "other.csv")
        error, output = io.StringIO(), io.StringIO()
        with patch("sys.argv", ["slab_pressure", str(first), str(second)]), \
                patch("sys.stdout", output), patch("sys.stderr", error), self.assertRaises(SystemExit) as status:
            slab.main()
        self.assertEqual(status.exception.code, 2)
        self.assertIn("Incomplete pressure study", error.getvalue())
        self.assertEqual(output.getvalue(), "")
        with self.assertRaisesRegex(ValueError, "schedule or step"):
            slab.load(self.write(history()*2))
        first.write_text("backend,fine_n,mode\n")
        with self.assertRaisesRegex(ValueError, "CSV header"):
            slab.load(first)


if __name__ == "__main__":
    unittest.main()
