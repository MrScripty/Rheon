"""Physical-window integration and input matching for bracket startup studies."""

import csv
import io
import json
import math
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from bracket_startup import inlet_volume, study
from compare_bracket_walls import FIELDS, OPEN, STENCIL_FIELDS, UNIT_FIELDS


def write_wall(path, edge, end, planar):
    # Constant 2 mPa tangential stress on every clipped inner rectangle.
    with path.open("w", encoding="utf-8", newline="") as source:
        writer = csv.writer(source)
        extra = STENCIL_FIELDS if planar else ()
        writer.writerow(["time_s", "patch", *FIELDS, *UNIT_FIELDS, *extra])
        i = math.ceil(edge * .42)
        distance = (i + .5) / edge - .42
        patch = 0
        for j in range(math.floor(edge * .42), math.ceil(edge * .79)):
            y0, y1 = max(j / edge, .42), min((j + 1) / edge, .79)
            for k in range(math.floor(edge * .28), math.ceil(edge * .72)):
                z0, z1 = max(k / edge, .28), min((k + 1) / edge, .72)
                meta = [distance, "full", ""] if planar else []
                writer.writerow([end, patch, .42, (y0+y1)/2, (z0+z1)/2, 1, 0, 0,
                                 (y1-y0)*(z1-z0), 0, .002, 0, i, j, k, distance, 1, 2, *meta])
                patch += 1
        outer = .21 - .5 / edge
        meta = [outer, "full", ""] if planar else []
        writer.writerow([end, patch, .21, .5, .5, -1, 0, 0, 1.4198 - .1628, 0, 1, 0,
                         0, 4, 5, outer, 1, 2, *meta])


class StartupTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.folder = Path(directory.name)

    def case(self, name, edge=10, times=(.125, .5, .75, 1.), target=.125, ramp=0.,
             planar=False, dual=False, traces=False, integrated=None):
        path = self.folder / (name + ".csv")
        write_wall(path, edge, times[-1], planar)
        with path.with_suffix(".history.csv").open("w", newline="", encoding="utf-8") as a, \
                path.with_suffix(".budget.csv").open("w", newline="", encoding="utf-8") as b:
            history, budget = csv.writer(a), csv.writer(b)
            history.writerow(OPEN)
            additional = ["dual_exterior_x_ns", "dual_blocked_x_ns", "closure_x_ns"] if dual else []
            if traces:
                additional += ["inlet_trace_x_ns", "outlet_trace_x_ns", "constrained_shear_x_ns"]
            if integrated is not None:
                additional.append("integrated")
            budget.writerow(["step", "time_s", "dt_s", "target_m_s", "ramp_s", "planar",
                             "inlet_start_m_s", "inlet_end_m_s", "inlet_pa", "outlet_pa",
                             "pressure_x_n", "viscous_x_n", "residual_x_ns", "inlet_center_pa",
                             "momentum_before_x_ns", "momentum_after_x_ns", "transport_x_ns",
                             "gravity_x_ns", "prescribed_change_x_ns", "inlet_pressure_x_ns",
                             "outlet_pressure_x_ns", "inlet_viscosity_x_ns", "outlet_viscosity_x_ns",
                             "wall_shear_x_ns", "solid_pressure_x_ns", "solid_viscosity_x_ns",
                             "solid_normal_x_ns", "pressure_discretization_x_ns",
                             "transport_residual_x_ns", "pressure_residual_x_ns",
                             "viscosity_residual_x_ns", "operator_residual_x_ns", *additional, "extra"])
            previous = 0.
            momentum = 0.
            start = 0. if ramp else target
            for index, t in enumerate(times):
                dt = t - previous
                x = min(t / ramp, 1) if ramp else 1
                end = target * (1 - (1 - x)**2 * (1 + 2*x))
                p = (-4, 2, 3, 4)[index % 4]
                v = (.5, -.25, 1., 1.)[index % 4]
                inlet_pressure = (2, 10, 4, 6)[index % 4]
                residual = (1., -1., -3., 5.)[index % 4] * 1e-6
                inlet = start * dt
                if integrated == 1 and previous < ramp:
                    # Simpson's rule is exact on the cubic part. Integrate
                    # the constant part of a crossing interval separately.
                    stop = min(t, ramp)
                    mid = (previous + stop) / (2 * ramp)
                    middle = target * mid**2 * (3 - 2*mid)
                    inlet = (stop - previous) * (start + 4*middle + end) / 6 + (t - stop)*target
                # Backflow cancels part of the gross outlet volume.
                history.writerow([index+1, t, dt, p, v, inlet, inlet + .01 - residual,
                                  .01, 0])
                # The projection's inlet centre is 0.5 Pa below the reconstructed face.
                centre = inlet_pressure - .5
                change = (end - start) / (2 * edge)
                constrained = -.005 if traces else 0.
                normal = .002 if traces else 0.
                after = (momentum + .1 + change + dt * (centre - 1 - p - v)
                         + normal + constrained + residual)
                operator = residual + .01 - .04 + constrained
                extra = [.05, .03, operator + .02] if dual else []
                if traces:
                    # The nonzero outlet strain is diagnostic only.
                    extra += [normal, .07, constrained]
                if integrated is not None:
                    extra.append(integrated)
                budget.writerow([index+1, t, dt, target, ramp, int(planar), start, end,
                                 inlet_pressure, 1, p, v, residual, centre, momentum, after,
                                 .1, 0, change, centre*dt, -dt, normal, 0, constrained, p*dt, v*dt,
                                 .01, .04, operator, .04, -.01-constrained, operator, *extra, 42])
                previous, start, momentum = t, end, after
        return f"{edge}={path}"

    def change(self, filename, row, field, value):
        path = self.folder / filename
        with path.open("r", encoding="utf-8", newline="") as source:
            records = list(csv.reader(source))
        records[row][records[0].index(field)] = value
        with path.open("w", encoding="utf-8", newline="") as output:
            csv.writer(output).writerows(records)

    def test_signed_window_totals_weight_each_accepted_interval(self):
        runs = [self.case("abrupt"), self.case("ramp", ramp=.5, dual=True)]
        rows = list(csv.DictReader(io.StringIO(study(runs, .5, as_csv=True))))
        self.assertEqual(len(rows), 4)
        first, hold, ramp, _ = rows
        self.assertEqual(first["window"], "startup")
        self.assertEqual(hold["window"], "hold")
        for key, expected in dict(
            pressure_impulse_x_ns=.25, viscous_impulse_x_ns=-.03125, impulse_x_ns=.21875,
            mean_force_x_n=.4375, peak_abs_force_x_n=3.5, mean_pressure_drop_pa=7.,
            volume_error_m3=0., residual_x_ns=0., max_step_volume_error_m3=1e-6,
            max_step_residual_x_ns=1e-6, inlet_m3=.0625, outlet_net_m3=.0625,
        ).items():
            self.assertAlmostEqual(float(first[key]), expected)
        self.assertEqual(first["endpoint_inner_shear_pa"], "")
        self.assertEqual(first["endpoint_inner_y_plus"], "")
        self.assertEqual(first["endpoint_inner_distance_m"], "")
        self.assertEqual(first["closure_x_ns"], "")
        self.assertAlmostEqual(float(ramp["operator_residual_x_ns"]), -.06)
        self.assertAlmostEqual(float(ramp["dual_exterior_x_ns"]), .1)
        self.assertAlmostEqual(float(ramp["dual_blocked_x_ns"]), .06)
        self.assertAlmostEqual(float(ramp["closure_x_ns"]), -.02)
        self.assertAlmostEqual(float(ramp["inlet_m3"]), .125 * .15625 * .375)
        for key, expected in dict(start_s=.5, end_s=1., mean_force_x_n=4.5,
                                  mean_pressure_drop_pa=4., volume_error_m3=2e-6,
                                  residual_x_ns=2e-6, endpoint_inner_shear_pa=.002,
                                  endpoint_inner_distance_m=.13, endpoint_inner_y_plus=2.).items():
            self.assertAlmostEqual(float(hold[key]), expected)
        report = study(runs, .5)
        self.assertIn("includes acceleration", report)
        self.assertIn("hold | 4 | 1750 | 500 | 2250 | 4500 | 5000 | 2 |", report)

    def test_connected_partial_matrix_allows_matching_halved_steps_in_any_order(self):
        fine = (.0625, .125, .3125, .5, .625, .75, .875, 1.)
        runs = [self.case("fine", edge=20, planar=True, times=fine),
                self.case("full"), self.case("coarse", edge=20),
                self.case("steady", edge=20, planar=True),
                self.case("ramp", edge=20, ramp=.5, planar=True)]
        report = study(runs, .5)
        self.assertIn("20³ | planar | 0 | 8", report)
        self.assertIn("20³ | planar | 500 | 4", report)
        self.assertIn("10³ | full-cell | 0 | 4", report)

    def test_average_snapshot_requires_an_unambiguous_budget_flag(self):
        runs = [self.case("planar", planar=True), self.case("avg", planar=True)]
        wall = self.folder / "avg.csv"
        header, *rows = wall.read_text().splitlines()
        wall.write_text("\n".join([header + ",wall_method", *(r + ",average" for r in rows)]) + "\n")
        with self.assertRaisesRegex(ValueError, "Wall method disagrees"):
            study(runs, .5)
        budget = self.folder / "avg.budget.csv"
        text = budget.read_text().replace("planar", "averaged")
        budget.write_text(text)
        self.assertIn("10³ | average |", study(runs, .5))
        budget.write_text(text.replace("extra", "planar"))
        with self.assertRaisesRegex(ValueError, "ambiguous wall method"):
            study(runs, .5)

    def test_operator_reaction_excludes_diagnostic_outlet_strain(self):
        runs = [self.case("old"), self.case("new", ramp=.5, traces=True, dual=True)]
        rows = list(csv.DictReader(io.StringIO(study(runs, .5, as_csv=True))))
        self.assertEqual(rows[0]["outlet_trace_x_ns"], "")
        for key, expected in dict(inlet_trace_x_ns=.004, outlet_trace_x_ns=.14,
                                  constrained_shear_x_ns=-.01, operator_residual_x_ns=-.07,
                                  residual_x_ns=0., closure_x_ns=-.03).items():
            self.assertAlmostEqual(float(rows[2][key]), expected)

    def test_offline_report_embeds_only_validated_data_for_partial_matrix(self):
        runs = [self.case("base"), self.case("ramp", ramp=.5, traces=True, dual=True),
                self.case("planar", ramp=.5, planar=True)]
        path = self.folder / "results.html"
        study(runs, .5, html=path)
        html = path.read_text(encoding="utf-8")
        self.assertNotIn(str(self.folder), html)
        self.assertNotIn("/*STUDY*/", html)
        data = json.loads(html.split('type="application/json">')[1].split('</script>')[0])
        self.assertEqual(len(data), 3)
        self.assertIsNone(data[0]["hold"]["closure_x_ns"])
        self.assertAlmostEqual(data[1]["startup"]["closure_x_ns"], -.03)
        self.assertEqual(data[1]["times"], [.125, .5, .75, 1.])
        self.assertEqual(data[1]["pressure"], [-4, 2, 3, 4])
        self.assertEqual(data[1]["viscous"], [.5, -.25, 1., 1.])
        self.assertEqual(data[1]["drop"], [1, 9, 3, 5])
        self.assertEqual(data[2]["method"], "planar")
        with self.assertRaises(FileExistsError):
            study(runs, .5, html=path)
        with self.assertRaisesRegex(ValueError, "one report format"):
            study(runs, .5, as_csv=True, html=path)
        self.assertEqual(path.read_text(encoding="utf-8"), html)

    def test_inlet_deficit_is_separate_from_flux_balance_when_a_step_spans_ramp_end(self):
        runs = [self.case("base"), self.case("late-step", ramp=.25)]
        abrupt, _, startup, hold = list(csv.DictReader(io.StringIO(study(runs, .5, as_csv=True))))
        self.assertAlmostEqual(float(abrupt["inlet_deficit_m3"]), 0.)
        self.assertAlmostEqual(float(startup["prescribed_inlet_m3"]), .125 * .375)
        self.assertAlmostEqual(float(startup["inlet_deficit_m3"]), .125 * .375 * .5)
        self.assertAlmostEqual(float(startup["volume_error_m3"]), 0.)
        self.assertAlmostEqual(float(hold["inlet_deficit_m3"]), 0.)

    def test_integrated_and_step_start_are_distinct_matched_starts(self):
        runs = [self.case("abrupt", integrated=0), self.case("start", ramp=.25),
                self.case("mean", ramp=.25, integrated=1)]
        rows = list(csv.DictReader(io.StringIO(study(runs, .5, as_csv=True))))
        self.assertEqual([r["integrated"] for r in rows], ["0", "0", "0", "0", "1", "1"])
        self.assertEqual(float(rows[2]["sampling_deficit_m3"]), .0234375)
        self.assertEqual(float(rows[4]["sampling_deficit_m3"]), 0.)
        self.assertEqual(float(rows[4]["inlet_m3"]), .046875)
        self.assertEqual(float(rows[5]["inlet_m3"]), .0625)
        for r in rows:
            self.assertAlmostEqual(float(r["inlet_deficit_m3"]), float(r["sampling_deficit_m3"]))
        self.assertIn("interval mean | startup", study(runs[1:], .5))
        self.assertIn("projected | hold", study(runs[::2], .5))
        path = self.folder / "triple.html"
        study(runs, .5, html=path)
        data = json.loads(path.read_text().split('type="application/json">')[1].split('</script>')[0])
        self.assertEqual([r["integrated"] for r in data], [False, False, True])
        self.assertEqual(data[2]["inlet"][:2], [.0029296875, .0439453125])
        self.assertEqual(data[1]["sampling_deficit"][:2], [.0029296875, .0205078125])

    def test_integrated_volume_is_verified_interval_by_interval(self):
        times = (.017, .159, .263, .5, 1.)
        runs = [self.case("old", times=times, ramp=.183, integrated=0),
                self.case("new", times=times, ramp=.183, integrated=1)]
        report = study(runs, .5, as_csv=True)
        row = list(csv.DictReader(io.StringIO(report)))[2]
        self.assertAlmostEqual(float(row["inlet_m3"]), .125 * (.5 - .183/2))
        # Preserve the total while swapping two intervals across the ramp end.
        with (self.folder / "new.history.csv").open() as source:
            history = list(csv.DictReader(source))
        for i, j in ((2, 3), (3, 2)):
            self.change("new.history.csv", i, "inlet_net_m3", history[j-1]["inlet_net_m3"])
        with self.assertRaisesRegex(ValueError, "inlet volume mismatch"):
            study(runs, .5)
        self.assertAlmostEqual(inlet_volume(.5, 1e-14, 1., 1.) / 1e-14, .5, places=13)

    def test_invalid_integrated_controls_are_rejected(self):
        base = self.case("base", ramp=.5)
        for flag in (2, -1, "1.0", "", "true"):
            with self.subTest(flag=flag), self.assertRaisesRegex(ValueError, "integrated flag"):
                study([base, self.case("bad", ramp=.5, integrated=flag)], .5)
        bad = self.case("bad", ramp=.5, integrated=1)
        self.change("bad.budget.csv", 4, "integrated", "0")
        with self.assertRaisesRegex(ValueError, "changing integrated"):
            study([base, bad], .5)
        for other, message in [
            (self.case("abrupt", integrated=1), "positive ramp"),
            (self.case("duplicate", ramp=.5, integrated=0), "Duplicate grid"),
            (self.case("duration", ramp=.25, integrated=1), "one positive ramp duration"),
            (self.case("wall", ramp=.5, planar=True, integrated=1), "matching controls"),
        ]:
            with self.subTest(other=other), self.assertRaisesRegex(ValueError, message):
                study([base, other], .5)

    def test_refinement_requires_matched_controls_at_each_halving(self):
        # The 4-step case uses a different grid. Its schedule alone cannot
        # serve as a time-refinement control for the 2-step case.
        runs = [self.case("base", times=(.5, 1.)),
                self.case("different", edge=20, times=(.25, .5, .75, 1.)),
                self.case("fine", edge=20, times=tuple(i / 8 for i in range(1, 9))),
                self.case("gap", times=tuple(i / 8 for i in range(1, 9)))]
        with self.assertRaisesRegex(ValueError, "matching controls"):
            study(runs, .5)

    def test_rejects_ambiguous_or_confounded_comparisons(self):
        base = self.case("base", ramp=.5)
        cases = [
            (base, "Duplicate grid"),
            (self.case("confounded", planar=True), "matching controls"),
            (self.case("other-speed", target=.2), "same target inlet speed"),
            (self.case("other-ramp", ramp=.25), "one positive ramp duration"),
            (self.case("late", ramp=.75), "extending into the hold"),
            (self.case("clock", times=(.25, .5, .75, 1.)), "matching accepted clocks"),
            (self.case("end", times=(.125, .5, .75, 1.1)), "matching accepted clocks"),
            (self.case("ratio", times=(.5, 1.)), "halve each accepted interval"),
            (self.case("missing", times=(.25, .75, 1.)), "accepted interior sample"),
        ]
        for other, expected in cases:
            with self.subTest(other=other), self.assertRaisesRegex(ValueError, expected):
                study([base, other], .5)
        for split in (0., -1., math.inf, math.nan, 1.):
            with self.subTest(split=split), self.assertRaisesRegex(ValueError, "split time"):
                study([base, self.case("second")], split)

    def test_rejects_isolated_budget_and_history_mismatches(self):
        base = self.case("base")
        for file, field, bad, expected in (
            ("budget", "target_m_s", .25, "changing inlet configuration"),
            ("budget", "ramp_s", 0., "changing inlet configuration"),
            ("budget", "time_s", .4, "clock disagrees"),
            ("budget", "dt_s", .3, "clock disagrees"),
            ("budget", "viscous_x_n", .2, "force disagrees"),
            ("budget", "pressure_x_n", .3, "force disagrees"),
            ("budget", "inlet_end_m_s", .06, "inlet profile mismatch"),
            ("budget", "inlet_start_m_s", .06, "inlet profile mismatch"),
            ("budget", "planar", "1", "Wall method disagrees"),
            ("budget", "outlet_pa", "nan", "Nonfinite budget"),
            ("budget", "extra", "inf", "Nonfinite budget"),
            ("budget", "step", "7", "budget step sequence"),
            ("budget", "momentum_before_x_ns", 123, "Discontinuous momentum"),
            ("budget", "momentum_after_x_ns", 123, "Inconsistent residual"),
            ("budget", "transport_x_ns", 0., "Inconsistent residual"),
            ("budget", "solid_pressure_x_ns", 0., "Inconsistent solid_pressure"),
            ("budget", "inlet_center_pa", 10., "Inconsistent inlet_pressure"),
            ("budget", "prescribed_change_x_ns", 0., "Inconsistent prescribed_change"),
            ("budget", "viscosity_residual_x_ns", 0., "Inconsistent residual"),
            ("budget", "solid_normal_x_ns", 0., "Inconsistent operator_residual"),
            ("budget", "dual_exterior_x_ns", 0., "Inconsistent closure"),
            ("budget", "dual_blocked_x_ns", 0., "Inconsistent closure"),
            ("budget", "closure_x_ns", 0., "Inconsistent closure"),
            ("budget", "constrained_shear_x_ns", 0., "Inconsistent operator_residual"),
            ("budget", "inlet_trace_x_ns", 0., "Inconsistent normal viscous"),
            ("budget", "outlet_viscosity_x_ns", .07, "Inconsistent normal viscous"),
            ("history", "expanded", 1, "without growth"),
            ("history", "inlet_net_m3", .0625, "inlet volume mismatch"),
        ):
            case = self.case("bad", ramp=.5, dual=True, traces=True)
            self.change(f"bad.{file}.csv", 2, field, bad)
            with self.subTest(field=field), self.assertRaisesRegex(ValueError, expected):
                study([base, case], .5)

    def test_rejects_missing_duplicate_or_incomplete_budget_columns_and_steps(self):
        runs = [self.case("base"), self.case("bad", ramp=.5)]
        path = self.folder / "bad.budget.csv"
        original = path.read_text(encoding="utf-8").splitlines()
        header, *rows = original
        for replacement, expected in (
            ([header.replace("planar", "flag"), *rows], "unique momentum budget columns"),
            ([header.replace("extra", "planar"), *rows], "unique momentum budget columns"),
            ([header.replace("extra", "closure_x_ns"), *rows], "incomplete dual"),
            ([header.replace("extra", "inlet_trace_x_ns"), *rows], "incomplete viscous trace"),
            ([header, rows[0] + ",", *rows[1:]], "budget column count"),
            ([header, *rows[:-1]], "cover the accepted history"),
            ([header, *rows, rows[-1]], "budget step sequence"),
        ):
            path.write_text("\n".join(replacement) + "\n", encoding="utf-8")
            with self.subTest(expected=expected), self.assertRaisesRegex(ValueError, expected):
                study(runs, .5)
        path.unlink()
        with self.assertRaises(FileNotFoundError):
            study(runs, .5)


if __name__ == "__main__":
    unittest.main()
