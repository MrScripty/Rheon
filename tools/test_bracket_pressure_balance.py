"""Independent surface and applied targets on the nonuniform ramp fixture."""

import math
import unittest

from bracket_pressure_balance import AREAS, BALANCE, FORCES, GROUPS, RESPONSE, analyse, compare
from test_bracket_response import ResponseFixture


class BalanceTests(ResponseFixture, unittest.TestCase):
    def balance(self, method="edge-strip"):
        self.fixture(method)
        header = self.data["budget"][0]
        count = (len(self.data["patches"])-1)//4
        self.data["balance"] = [BALANCE]
        for i, source in enumerate(self.data["response"][1:], 1):
            r = dict.fromkeys(BALANCE, 0.)
            r.update(zip(RESPONSE, source))
            b = dict(zip(header, self.data["budget"][i]))
            # The surface sees higher pressure force by a fixed amount.
            # Keep the independent fluid balance and stage identities intact.
            delta = .03125
            impulse = delta*r["dt_s"]
            b["transport_x_ns"] -= impulse
            b["dual_exterior_x_ns"] -= impulse
            for key in ("residual_x_ns", "pressure_residual_x_ns", "pressure_discretization_x_ns"):
                b[key] = impulse
            self.data["budget"][i] = [b[k] for k in header]
            r["total_linear_x_n"] = r["force_n"]
            r["total_cell_x_n"] = r["cell_force_n"]
            r["total_quadratic_x_n"] = r["force_n"] + .015625
            r["force_n"] -= delta
            r["transport_x_n"] -= delta
            r["total_applied_x_n"] = r["force_n"]
            r["patches"] = r["total_patches"] = count
            area = r["total_area_m2"] = math.fsum(AREAS.values())
            r["total_quadratic_area_m2"] = .75*area
            refined = int(bool(r["wall_strips"]))
            for g, share, n in (("refined", .25*refined, refined),
                                ("unrefined", 1-.25*refined, count-refined)):
                r[g+"_patches"] = n
                r[g+"_area_m2"] = share*area
                r[g+"_quadratic_area_m2"] = .75*share*area
                for key in FORCES:
                    r[f"{g}_{key}"] = r["total_"+key]*share
            self.data["balance"].append([r[k] for k in BALANCE])
        for name in ("budget", "balance"):
            self.write(name)

    def test_signed_nonuniform_means_and_independent_momentum(self):
        for method in ("edge-strip", "full-cell", "planar", "average"):
            self.balance(method)
            result = analyse(self.folder)
            self.assertEqual(result["wall_method"], method)
            self.assertAlmostEqual(result["startup"]["mean_force_n"], .2552-.03125)
            hold = result["hold"]
            self.assertAlmostEqual(hold["mean_surface_drag_n"], 4*.2552)
            self.assertAlmostEqual(hold["mean_pressure_n"]["total"]["quadratic"][0], 4*.2552+.015625)
            self.assertAlmostEqual(hold["mean_force_n"], 4*.2552-.03125)
            self.assertLess(hold["peak_abs_momentum_difference_n"], 1.e-14)
            self.assertAlmostEqual(hold["mean_wall_n"]+hold["mean_strip_internal_n"]+hold["mean_bulk_n"],
                                   hold["mean_stage_n"]["viscosity"]["total"])
            (self.folder/"patches.csv").unlink()
            self.assertEqual(result, analyse(self.folder))

    def test_inconsistent_coverage_and_transverse_forces_are_rejected(self):
        self.balance()
        for key, value in (("refined_area_m2", -1), ("total_patches", 1),
                           ("total_quadratic_area_m2", 1.5), ("unrefined_patches", 1.5),
                           ("mixed_applied_z_n", .1), ("mixed_patches", 1),
                           ("refined_cell_x_n", .1), ("total_linear_y_n", .5),
                           ("total_quadratic_z_n", "nan")):
            with self.subTest(key=key), self.assertRaises(ValueError):
                row = self.data["balance"][2]
                original = row[BALANCE.index(key)]
                row[BALANCE.index(key)] = value
                self.write("balance")
                row[BALANCE.index(key)] = original
                analyse(self.folder)

    def test_rescaling_every_group_cannot_mask_a_different_load(self):
        for field in ("applied", "cell", "linear"):
            self.balance()
            row = self.data["balance"][2]
            for g in GROUPS:
                row[BALANCE.index(f"{g}_{field}_x_n")] *= 2.
            self.write("balance")
            with self.subTest(field=field), self.assertRaisesRegex(ValueError, "disagrees"):
                analyse(self.folder)

    def test_wrong_target_with_consistent_stage_sum_fails_against_budget(self):
        self.balance()
        r = self.data["balance"][1]
        for key in ("force_n", "total_applied_x_n", "unrefined_applied_x_n", "transport_x_n"):
            r[BALANCE.index(key)] += .03125
        self.write("balance")
        with self.assertRaisesRegex(ValueError, "Momentum reaction"):
            analyse(self.folder)

    def test_comparison_separates_density_and_alignment_from_wall_and_clock_changes(self):
        self.balance("edge-strip@0.0078125")
        run = analyse(self.folder)
        a = dict(run, edge=60, wall_strips=24, offset_cells=(0., 0., 0.))
        b = dict(a, edge=160, wall_strips=9, hold=dict(a["hold"], mean_surface_drag_n=1.25))
        diff = compare(a, b)
        self.assertTrue(diff["same_face_positions_within_cells"])
        self.assertAlmostEqual(diff["fine_minus_coarse"]["hold"]["mean_surface_drag_n"], 1.25-.2552*4)
        self.assertFalse(compare(a, dict(b, edge=80, wall_strips=18))["same_face_positions_within_cells"])
        for change in (dict(wall_strips=10), dict(strip_depth_m=None), dict(edge=60),
                       dict(offset_cells=(.25, 0., 0.)), dict(intervals_s=[(.5, .5)]),
                       dict(wall_method="strip"), dict(target_m_s=.9), dict(ramp_s=.1)):
            with self.subTest(change=change), self.assertRaises(ValueError):
                compare(a, dict(b, **change))

    def test_density_comparison_requires_identical_taper_and_forcing(self):
        self.balance("tapered-strip@0.0078125")
        coarse = dict(analyse(self.folder), edge=64, offset_cells=(0., 0., 0.))
        fine = dict(coarse, edge=128, wall_strips=4)
        self.assertEqual(compare(coarse, fine)["nominal_layers_per_m"], 512)
        for method in ("edge-strip", "tapered-strip-forced"):
            with self.subTest(method=method), self.assertRaisesRegex(ValueError, "Changed wall_method"):
                compare(coarse, dict(fine, wall_method=method+"@0.0078125"))

    def test_upstream_schema_is_rejected(self):
        self.fixture()
        self.data["balance"] = self.data["response"]
        self.write("balance")
        with self.assertRaisesRegex(ValueError, "99-column"):
            analyse(self.folder)

    def test_density_changes_match_graded_spacing_and_first_layer_minimum(self):
        self.balance("edge-strip@0.0078125")
        run = analyse(self.folder)
        label = "edge-strip@0.0078125#core=all#outer="
        a = dict(run, edge=96, offset_cells=(0., 0., 0.), wall_strips=32, wall_method=label+"8#first=3")
        b = dict(a, edge=128, wall_strips=24, wall_method=label+"6#first=3")
        diff = compare(a, b)
        self.assertEqual(diff["nominal_outer_layers_per_m"], 768)
        self.assertEqual(diff["first_layers"], 3)
        for other in ("6", "6#first=2", "8#first=3"):
            with self.subTest(other=other), self.assertRaisesRegex(ValueError, "outer layer spacing"):
                compare(a, dict(b, wall_method=label+other))
