"""Signed upstream load, nonuniform integrated clock, and shifted bracket fixtures."""

import csv
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from bracket_patches import HEADER
from bracket_response import (BUDGET, DUAL, ENERGY, LEDGER, OPEN, RESPONSE, TRACES,
                              analyse, strip_depth, strip_selection)
from test_bracket_patches import geometry


class ResponseFixture:
    def setUp(self):
        root = TemporaryDirectory()
        self.addCleanup(root.cleanup)
        self.folder = Path(root.name)

    def write(self, name):
        with (self.folder/(name+".csv")).open("w", newline="") as f:
            csv.writer(f).writerows(self.data[name])

    def fixture(self, method="strip", duration=1.):
        family = method.partition("@")[0].removesuffix("-forced")
        strips = 8 if family in ("strip", "edge-strip", "tapered-strip") else 0
        extra = ("wall_strips",) if strips else ()
        suffix = (strips,) if strips else ()
        ledger = LEDGER if strips else (*BUDGET, *DUAL, *TRACES, "integrated")
        if method == "average":
            ledger = tuple("averaged" if k == "planar" else k for k in ledger)
        self.data = dict(history=[(*OPEN, *extra)], budget=[ledger],
                         patches=[(*HEADER, *extra)], response=[RESPONSE])
        offsets = (.25, -.5, .125)
        n = 8
        surfaces = list(geometry(n, tuple(v/n for v in offsets)))
        count = sum(vector[0] < 0 for *_, vector in surfaces)
        previous = start = volume = 0.
        # Ramp endpoint at half time. The signed amplitude averages are 1 and 4.
        for i, (fraction, a) in enumerate([(.125, -2.), (.5, 2.), (.75, 2.), (1., 6.)], 1):
            t = fraction*duration
            dt = t - previous
            speed = .15625 if i == 1 else 1.
            cumulative = (.0068359375 if i == 1 else fraction - .25)*duration
            inlet = cumulative - volume
            for j, (_, _, cell, xyz, vector) in enumerate(surfaces):
                p = a if vector[0] < 0 else 0.
                centre = .75*a if cell % n == 1 else 0.
                self.data["patches"].append([i, t, dt, j, cell, *xyz, *vector, p, centre,
                                              0., 0., 0., *suffix])
            force = .2552 * a
            self.data["history"].append([i, t, dt, force, 0., inlet, inlet, 0., 0, *suffix])
            change = (speed-start)/(2*n)
            b = dict.fromkeys(ledger, 0.)
            b.update(step=i, time_s=t, dt_s=dt, pressure_x_n=force, target_m_s=1., ramp_s=.5*duration,
                     integrated=1, planar=int(method == "planar"), averaged=int(method == "average"),
                     wall_strips=strips,
                     inlet_start_m_s=start, inlet_end_m_s=speed, prescribed_change_x_ns=change,
                     solid_pressure_x_ns=force*dt, transport_x_ns=force*dt-change,
                     dual_exterior_x_ns=force*dt-change)
            self.data["budget"].append([b[k] for k in ledger])
            # A signed strip subset can oppose the net viscosity. Its wall
            # link may exceed the total because other contributions cancel.
            acceleration = .125*(speed-start)/dt
            residual = -a/64
            r = dict.fromkeys(RESPONSE, 0.)
            r.update(step=i, time_s=t, dt_s=dt, edge=n, patches=count, wall_method=method,
                     wall_strips=strips, offset_x_cells=.25, offset_y_cells=-.5, offset_z_cells=.125,
                     force_n=force, cell_force_n=.75*force, residual_n=residual,
                     transport_x_n=force-acceleration-.125*a-residual, inlet_x_n=acceleration,
                     viscosity_y_n=.25*a, viscosity_z_n=-.125*a, fallback_x_n=-.0625*a)
            if strips:
                r.update(strip_x_n=-.125*a, strip_z_n=.0625*a, strip_wall_y_n=.25*a)
            self.data["response"].append([r[k] for k in RESPONSE])
            previous, start, volume = t, speed, cumulative
        for name in self.data:
            self.write(name)


class ResponseTests(ResponseFixture, unittest.TestCase):
    def test_tapered_strips_require_a_canonical_depth_and_exclude_core_selection(self):
        for stem in ("tapered-strip", "tapered-strip-forced"):
            label = stem+"@0.0125"
            self.fixture(label)
            result = analyse(self.folder)
            self.assertEqual(result["wall_method"], label)
            self.assertEqual(result["wall_strips"], 8)
            self.assertEqual(result["strip_depth_m"], .0125)
            self.reject("response", "wall_method", label.replace("tapered-", "edge-"),
                        "Changing response grid, wall method")
            for suffix in ("", "@", "@0", "@-1", "@NaN", "@inf", "@0.01250"):
                with self.subTest(label=stem+suffix), self.assertRaisesRegex(ValueError, "strip depth"):
                    strip_depth(stem+suffix, 8)
            for suffix in ("#core=x", "#core=all#outer=4", "#core=tip#outer=4#first=2"):
                with self.subTest(label=label+suffix), self.assertRaisesRegex(ValueError, "core selection"):
                    strip_depth(label+suffix, 8)
            for count in (0, 1, 33):
                with self.subTest(strips=count), self.assertRaisesRegex(ValueError, "strip count"):
                    strip_depth(label, count)

    def test_physical_depth_preserves_force_terms_and_requires_one_label(self):
        for method in ("strip", "edge-strip", "strip-forced", "edge-strip-forced"):
            self.fixture(method)
            expected = analyse(self.folder)
            self.assertNotIn("strip_depth_m", expected)
            label = method+"@0.0125"
            self.fixture(label)
            self.assertEqual(analyse(self.folder), dict(expected, wall_method=label, strip_depth_m=.0125))
            for other in (method, method+"@0.012", method+"@0.01250"):
                self.reject("response", "wall_method", other)

    def test_depth_uses_positive_finite_rust_display_on_strip_methods_only(self):
        # Rust displays ordinary decimals even where Python changes to
        # exponent notation. The last example is exactly halfway in binary.
        for text in ("0.0000001", "1", "100000000000000000000", "123456789012345.13"):
            self.assertEqual(strip_depth("strip@"+text, 8), float(text))
        for text in ("", "0", "-0", "-0.1", "inf", "NaN", ".0125", "+0.1", " 0.125", "0.1 ",
                     "1.", "1.0", "0.1250", "1e-7", "00.1", "0.1@0.2", "0.01_25",
                     "0.012500000000000001", "123456789012345.12"):
            with self.subTest(depth=text), self.assertRaisesRegex(ValueError, "strip depth"):
                strip_depth("edge-strip@"+text, 8)
        for label, strips in [("full-cell@0.1", 0), ("planar@0.1", 0), ("planar-forced", 0),
                              ("strip-forced-forced", 8), ("edge-strip-forced", 0),
                              ("strip@0.1", 0), ("edge-strip@0.1", 33), ("strip-x@0.1", 8)]:
            with self.subTest(label=label), self.assertRaisesRegex(ValueError, "wall method"):
                strip_depth(label, strips)

    def test_core_requires_an_unshifted_tiled_edge_method_with_depth(self):
        valid = "edge-strip-forced@0.0125#core=inner"
        self.assertEqual(strip_depth(valid, 16), .0125)
        self.fixture(valid)
        with self.assertRaisesRegex(ValueError, "centred grid"):
            analyse(self.folder)
        for label in ("strip@0.0125#core=x", "edge-strip#core=x", "edge-strip@0.0125#core=",
                      "edge-strip@0.0125#core=full", valid+"#core=z", "planar#core=tip"):
            with self.subTest(label=label), self.assertRaisesRegex(ValueError, "core selection"):
                strip_depth(label, 16)

    def test_outer_count_requires_a_core_and_a_smaller_canonical_integer(self):
        for stem in ("edge-strip", "edge-strip-forced"):
            label = stem+"@0.0078125"
            for count in (2, 8, 15):
                method = label+f"#core=all#outer={count}"
                self.assertEqual(strip_depth(method, 16), .0078125)
                self.assertEqual(strip_selection(method, 16), ("all", count, None))
            for value in ("", "0", "1", "16", "32", "-2", "02", "+8", "2.0", " 8", "8#outer=4"):
                with self.subTest(value=value), self.assertRaisesRegex(ValueError, "outer"):
                    strip_depth(label+"#core=all#outer="+value, 16)
            for suffix in ("#outer=8", "#outer=8#core=tip", "#core=full#outer=8"):
                with self.assertRaisesRegex(ValueError, "core selection"):
                    strip_depth(label+suffix, 16)

    def test_first_layer_minimum_is_a_canonical_count_on_graded_strips_only(self):
        for method in ("edge-strip", "edge-strip-forced"):
            stem = method+"@0.0078125"
            graded = stem+"#core=tip#outer=6"
            for minimum in (1, 3, 6):
                label = graded+f"#first={minimum}"
                self.assertEqual(strip_depth(label, 24), .0078125)
                self.assertEqual(strip_selection(label, 24), ("tip", 6, minimum))
            for value in ("", "0", "7", "24", "03", "-1", "+3", "3.0", " 3", "3#first=2"):
                with self.subTest(value=value), self.assertRaisesRegex(ValueError, "first-layer minimum"):
                    strip_depth(graded+"#first="+value, 24)
            for suffix in ("#first=3", "#core=all#first=3", "#core=all#first=3#outer=6"):
                with self.assertRaisesRegex(ValueError, "requires graded strips"):
                    strip_depth(stem+suffix, 24)

    def test_optional_viscous_rows_agree_with_forcing_label_and_clock(self):
        self.fixture("edge-strip-forced@0.015625")
        expected = analyse(self.folder)
        header = (*ENERGY, "strip_source_work_j", "strip_reset_work_j")
        self.data["viscous"] = [header]
        for r in self.data["response"][1:]:
            w = dict.fromkeys(header, 0.)
            w.update(dict(zip(RESPONSE, r)))
            w.update(strip_source_work_j=-.5, strip_reset_work_j=.5)
            self.data["viscous"].append([w[k] for k in header])
        self.write("viscous")
        self.assertEqual(analyse(self.folder), expected)
        for field, value, error in (("dt_s", .01, "viscous clock"), ("offset_z_cells", .25, "placement"),
                                    ("wall_strips", 16, "viscous clock"),
                                    ("strip_source_work_j", .5, "strip work"),
                                    ("strip_reset_work_j", "nan", "Nonfinite")):
            self.reject("viscous", field, value, error)
        for row in self.data["response"][1:]:
            row[RESPONSE.index("wall_method")] = "edge-strip@0.015625"
        self.write("response")
        with self.assertRaisesRegex(ValueError, "forcing label"):
            analyse(self.folder)

    def test_edge_strip_has_the_same_force_and_ledger_contract_as_strip(self):
        self.fixture("edge-strip")
        self.assertEqual(analyse(self.folder)["wall_method"], "edge-strip")
        self.reject("response", "wall_method", "strip")

    def test_time_weighted_stages_and_overlapping_wall_contributions(self):
        self.fixture()
        result = json.loads(json.dumps(analyse(self.folder), allow_nan=False))
        self.assertEqual(result["offset_cells"], [.25, -.5, .125])
        self.assertEqual(result["area_m2"], .2552)
        for label, scale in [("startup", 1.), ("hold", 4.)]:
            w = result[label]
            self.assertEqual(w["steps"], 2)
            self.assertAlmostEqual(w["mean_force_n"], .2552*scale)
            self.assertAlmostEqual(w["mean_cell_force_n"], .75*.2552*scale)
            self.assertAlmostEqual(w["mean_reconstruction_n"], .25*.2552*scale)
            self.assertAlmostEqual(w["mean_residual_n"], -scale/64)
            self.assertAlmostEqual(w["mean_predicted_n"], (.2552+1/64)*scale)
            self.assertEqual(w["mean_stage_n"]["viscosity"]["y"], .25*scale)
            self.assertEqual(w["mean_strip_subset_by_normal_n"]["total"], -.0625*scale)
            self.assertEqual(w["mean_other_viscosity_n"], .1875*scale)
            self.assertEqual(w["mean_strip_wall_by_normal_n"]["y"], .25*scale)
            self.assertEqual(w["mean_fallback_by_normal_n"]["x"], -.0625*scale)
            self.assertEqual(w["mean_wall_n"], .1875*scale)
            self.assertEqual(w["mean_bulk_and_internal_n"], -.0625*scale)
        self.assertEqual(result["startup"]["mean_stage_n"]["inlet"]["total"], .25)
        self.assertEqual(result["hold"]["mean_stage_n"]["inlet"]["total"], 0.)

    def test_original_methods_reject_strip_terms_and_wrong_budget_flags(self):
        for method in ("planar", "full-cell"):
            self.fixture(method)
            run = analyse(self.folder)
            self.assertEqual(run["wall_method"], method)
            self.assertEqual(run["startup"]["mean_strip_subset_by_normal_n"]["total"], 0.)
            for name, field, value in [("budget", "planar", int(method == "full-cell")),
                                       ("response", "strip_z_n", .1), ("response", "strip_wall_y_n", .1)]:
                self.reject(name, field, value)

    def test_average_requires_matching_ledger_and_no_strips(self):
        self.fixture("average")
        self.assertEqual(analyse(self.folder)["wall_method"], "average")
        self.reject("budget", "averaged", 0, "Wall method or subdivisions disagree")
        for method, strips in (("average", 8), ("average@0.1", 0)):
            with self.assertRaisesRegex(ValueError, "Invalid wall method"):
                strip_depth(method, strips)
        self.data["budget"][0] = [k if k != "averaged" else "planar" for k in self.data["budget"][0]]
        self.write("budget")
        with self.assertRaisesRegex(ValueError, "columns in .*budget.csv"):
            analyse(self.folder)

    def reject(self, name, field, value, error="."):
        rows = self.data[name]
        j = rows[0].index(field)
        old = rows[2][j]
        rows[2][j] = value
        self.write(name)
        with self.subTest(file=name, field=field), self.assertRaisesRegex(ValueError, error):
            analyse(self.folder)
        rows[2][j] = old
        self.write(name)

    def test_reject_corrupt_or_mixed_inputs(self):
        self.fixture()
        for name in self.data:
            self.reject(name, "dt_s", .3)
            self.reject(name, "wall_strips", 12)
        for name, field, value in [
            ("history", "expanded", 1), ("history", "inlet_net_m3", .2),
            ("budget", "integrated", 0), ("budget", "closure_x_ns", .1),
            ("response", "wall_method", "planar"), ("response", "offset_z_cells", .25),
            ("response", "edge", 16), ("response", "strip_wall_x_n", "nan"),
            ("response", "oblique_n", .1), ("response", "cell_force_n", 0.),
            ("response", "residual_n", 2/64), ("response", "prior_z_n", .1),
            ("patches", "pressure_pa", -90.), ("patches", "x_m", .21),
        ]:
            self.reject(name, field, value)

    def test_consistently_wrong_metadata_or_self_balancing_force_rejected_by_geometry(self):
        for field, error in [("patches", "patch count"), ("offset_x_cells", "bracket face"),
                             ("force_n", "Upstream force_n")]:
            self.fixture()
            for row in self.data["response"][1:]:
                row[RESPONSE.index(field)] += 1
                if field == "force_n":
                    row[RESPONSE.index("transport_x_n")] += 1
            self.write("response")
            with self.subTest(field=field), self.assertRaisesRegex(ValueError, error):
                analyse(self.folder)

    def test_boundary_checks_even_if_stage_totals_are_unchanged(self):
        for i, field, error in [
            (1, "prior_y_n", "from rest"),
            (2, "inlet_x_n", "speed change"),
            (3, "inlet_x_n", "speed change"),
            (4, "forcing_z_n", "body forcing"),
        ]:
            self.fixture()
            row = self.data["response"][i]
            row[RESPONSE.index(field)] += .25
            row[RESPONSE.index("transport_x_n")] -= .25
            self.write("response")
            with self.subTest(step=i, field=field), self.assertRaisesRegex(ValueError, error):
                analyse(self.folder)

    def test_reject_old_schema_and_truncated_runs(self):
        for name in ("response", "history", "budget", "patches"):
            self.fixture()
            self.data[name].pop()
            self.write(name)
            with self.subTest(file=name), self.assertRaises(ValueError):
                analyse(self.folder)
        self.fixture()
        self.data["response"] = [row[:-7] for row in self.data["response"]]
        self.write("response")
        with self.assertRaisesRegex(ValueError, "39-column pressure response"):
            analyse(self.folder)


if __name__ == "__main__":
    unittest.main()
