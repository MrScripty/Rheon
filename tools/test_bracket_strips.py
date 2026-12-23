"""Synthetic integrated inlet, nonuniform clock and independent clipped geometry."""

import csv
import json
import math
import shutil
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from bracket_depth import compare
from bracket_response import RESPONSE
from bracket_strips import ENERGY, HEADER, LEDGER, OPEN, UNITS, analyse
from test_bracket_patches import geometry


class StripTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.folder = Path(directory.name)
        self.inputs = {}
        for name, fields in (("history", (*OPEN, "wall_strips")), ("budget", LEDGER),
                             ("viscous", ENERGY), ("patches", (*HEADER, "wall_strips")),
                             ("units", UNITS)):
            self.inputs[name] = [fields]

        n = 16
        surfaces = list(geometry(n, (0., 0., 0.)))
        for i, (axis, _, cell, xyz, vector) in enumerate(surfaces):
            area = math.hypot(*vector)
            normal = [x/area for x in vector]
            anchor = [cell//n**d % n + int(normal[d]) for d in range(3)]
            sample = normal[axis]*((anchor[axis]+.5)/n - xyz[axis])
            shares = [0., 0., 0.]
            label = "full"
            # A central upstream cell and the four neighbours that share
            # its staggered tangential faces supply four complete columns.
            if normal[0] == -1:
                dy, dz = abs(anchor[1]-6), abs(anchor[2]-6)
                if dy+dz == 0:
                    shares = [0., 1., 1.]
                    label = "strip"
                elif dy+dz == 1:
                    shares = [0., .5*dy, .5*dz]
                    label = "strip-partial"
            distance = .00375 if label == "strip" else sample
            self.inputs["units"].append([1., i, cell, *xyz, *normal, area, 0., 0., 0.,
                                          0., *anchor, distance, 0., 0., sample, label, "", *shares, 8])

        start = prev = volume = 0.
        for step, (t, amplitude) in enumerate([(.125, -2.), (.5, 2.), (1., 4.)], 1):
            dt = t-prev
            end = .15625 if step == 1 else 1.
            cumulative = .0068359375 if step == 1 else t-.25
            inlet = cumulative-volume
            for i, (_, _, cell, xyz, vector) in enumerate(surfaces):
                p = amplitude if vector[0] < 0 else 0.
                shear = amplitude if vector[2] < 0 else 0.
                self.inputs["patches"].append([step, t, dt, i, cell, *xyz, *vector, p, 0., shear, 0., 0., 8])
            p, shear = .2552*amplitude, .1995*amplitude
            self.inputs["history"].append([step, t, dt, p, shear, inlet, inlet, 0., 0, 8])
            prescribed = (end-start)/(2*n)
            transport = (p+shear-.0125)*dt-prescribed
            ledger = dict.fromkeys(LEDGER, 0.)
            ledger.update(step=step, time_s=t, dt_s=dt, wall_strips=8, target_m_s=1., ramp_s=.5,
                          inlet_start_m_s=start, inlet_end_m_s=end, integrated=1,
                          pressure_x_n=p, viscous_x_n=shear, solid_pressure_x_ns=p*dt,
                          solid_viscosity_x_ns=shear*dt, prescribed_change_x_ns=prescribed,
                          transport_x_ns=transport, dual_exterior_x_ns=transport,
                          residual_x_ns=.0125*dt, pressure_residual_x_ns=.0125*dt,
                          pressure_discretization_x_ns=.0125*dt)
            self.inputs["budget"].append([ledger[k] for k in LEDGER])
            damping = .03125 if step == 1 else .015625
            work = dict.fromkeys(ENERGY, 0.)
            work.update(step=step, time_s=t, dt_s=dt, wall_strips=8, edge=n, kinetic_before_j=2.,
                        kinetic_after_j=2.-dt-damping+.0625, dissipation_w=1., arithmetic_budget_j=1e-12,
                        implicit_damping_j=damping, explicit_correction_j=.0625)
            self.inputs["viscous"].append([work[k] for k in ENERGY])
            start, prev, volume = end, t, cumulative
        for name in self.inputs:
            self.write(name)

    def write(self, name):
        with (self.folder/(name+".csv")).open("w", newline="") as stream:
            csv.writer(stream).writerows(self.inputs[name])

    def add_response(self, label):
        count = sum(row[0] == 1 and row[8] < 0 for row in self.inputs["patches"][1:])
        rows = [RESPONSE]
        for step, t, dt, pressure, *_ in self.inputs["history"][1:]:
            r = dict.fromkeys(RESPONSE, 0.)
            r.update(step=step, time_s=t, dt_s=dt, edge=16, wall_method=label, wall_strips=8,
                     patches=count, force_n=pressure, transport_x_n=pressure)
            rows.append([r[k] for k in RESPONSE])
        self.inputs["response"] = rows
        self.write("response")

    def test_optional_response_identifies_depth_while_preserving_unlabelled_results(self):
        expected = analyse(self.folder)
        for method in ("strip", "edge-strip"):
            self.add_response(method)
            self.assertEqual(analyse(self.folder), expected)
            label = method+"@0.0125"
            self.add_response(label)
            self.assertEqual(analyse(self.folder), dict(expected, wall_method=label, strip_depth_m=.0125))

    def add_forcing(self):
        # Move .125 N s of the first impulse from transport to inlet
        # viscosity. The interval-mean speed is .0546875 m/s.
        b = self.inputs["budget"][1]
        for key in ("transport_x_ns", "dual_exterior_x_ns"):
            b[LEDGER.index(key)] -= .125
        for key in ("inlet_viscosity_x_ns", "inlet_trace_x_ns"):
            b[LEDGER.index(key)] = .125
        self.write("budget")
        rows = self.inputs["viscous"]
        rows[0] = (*ENERGY, "strip_source_work_j", "strip_reset_work_j")
        for row, terms, work in zip(rows[1:], [(.25, -.1875), (-.125, .0625), (-.25, .125)],
                                    [.0625+.0068359375, -.0625, -.125], strict=True):
            row[ENERGY.index("prescribed_work_j")] = work
            row[ENERGY.index("kinetic_after_j")] += work
            row.extend(terms)
        self.write("viscous")

    def test_forced_work_includes_mean_inlet_traction_and_both_signed_terms_once(self):
        self.add_forcing()
        expected = analyse(self.folder)
        self.assertTrue(expected["wall_strip_forcing"])
        startup, hold = expected["startup"], expected["hold"]
        self.assertEqual(startup["strip_source_work_j"], .125)
        self.assertEqual(startup["strip_reset_work_j"], -.125)
        self.assertEqual(startup["prescribed_work_j"], .0068359375)
        self.assertEqual(hold["strip_source_work_j"], -.25)
        self.assertEqual(hold["strip_reset_work_j"], .125)
        self.assertEqual(hold["prescribed_work_j"], -.125)
        self.add_response("strip-forced")
        self.assertEqual(analyse(self.folder), dict(expected, wall_method="strip-forced"))
        self.add_response("edge-strip-forced@0.015625")
        self.assertEqual(analyse(self.folder), dict(expected, wall_method="edge-strip-forced@0.015625",
                                                    strip_depth_m=.015625))
        rows = self.inputs["viscous"]
        for i, value, error in [(-1, -.1875+1e-13, "strip work"), (-2, -.25, "strip work"),
                                (-1, "nan", "Nonfinite"), (-2, "inf", "Nonfinite")]:
            old, rows[1][i] = rows[1][i], value
            self.write("viscous")
            with self.subTest(value=value), self.assertRaisesRegex(ValueError, error):
                analyse(self.folder)
            rows[1][i] = old

    def test_forced_work_pair_and_method_must_agree(self):
        self.add_response("edge-strip-forced")
        with self.assertRaisesRegex(ValueError, "forcing label"):
            analyse(self.folder)
        self.add_forcing()
        self.add_response("edge-strip")
        with self.assertRaisesRegex(ValueError, "forcing label"):
            analyse(self.folder)
        self.add_response("edge-strip-forced")
        rows = self.inputs["viscous"]
        for field in ("strip_source_work_j", "strip_reset_work_j"):
            i = rows[0].index(field)
            self.inputs["viscous"] = [r[:i]+r[i+1:] for r in rows]
            self.write("viscous")
            with self.subTest(missing=field), self.assertRaisesRegex(ValueError, "strip columns"):
                analyse(self.folder)
        self.inputs["viscous"] = [(*r[:-2], r[-1], r[-2]) for r in rows]
        self.write("viscous")
        with self.assertRaisesRegex(ValueError, "trailing strip columns"):
            analyse(self.folder)

    def test_depth_comparison_rejects_a_change_in_forcing(self):
        self.add_response("edge-strip")
        ref = self.folder/"reference"
        ref.mkdir()
        for src in self.folder.glob("*.csv"):
            shutil.copyfile(src, ref/src.name)
        self.add_forcing()
        self.add_response("edge-strip-forced@0.0125")
        full = next(r for r in self.inputs["units"] if "strip" in r)
        full[UNITS.index("normal_distance_m")] = .003125
        self.write("units")
        with self.assertRaisesRegex(ValueError, "Changed grid, method"):
            compare(ref, [self.folder])

    def test_tapered_depth_controls_preserve_first_spacing_and_distinguish_tail_rules(self):
        self.add_forcing()
        self.add_response("tapered-strip-forced@0.03")
        ref = self.folder/"reference"
        ref.mkdir()
        for src in self.folder.glob("*.csv"):
            shutil.copyfile(src, ref/src.name)
        # The new depth leaves two fine layers over the first .0125 m.
        # Tapering starts beyond those layers, so the same y+ check applies.
        self.add_response("tapered-strip-forced@0.0125")
        with self.assertRaisesRegex(ValueError, "First sample"):
            compare(ref, [self.folder])
        full = next(r for r in self.inputs["units"] if "strip" in r)
        full[UNITS.index("normal_distance_m")] = .003125
        self.write("units")
        study = compare(ref, [self.folder])
        self.assertEqual(study["wall_method"], "tapered-strip-forced")
        self.assertEqual(study["runs"][0]["strip_depth_m"], .0125)
        self.add_response("edge-strip-forced@0.0125")
        with self.assertRaisesRegex(ValueError, "Changed grid, method"):
            compare(ref, [self.folder])
        self.add_response("tapered-strip@0.0125")
        with self.assertRaisesRegex(ValueError, "forcing label"):
            analyse(self.folder)

    def test_optional_response_must_match_the_strip_run(self):
        for key, value, error in [
            ("offset_y_cells", .25, "placement"), ("wall_strips", 4, "subdivisions"),
            ("edge", 32, "grid"), ("dt_s", .2, "clock"), ("patches", 1, "patch count"),
            ("cell_force_n", .05, "Upstream cell_force_n"), ("wall_method", "strip@0.01", "Changing"),
        ]:
            self.add_response("strip@0.0125")
            rows = self.inputs["response"]
            for row in rows[1:2] if key == "wall_method" else rows[1:]:
                row[RESPONSE.index(key)] = value
            self.write("response")
            with self.subTest(field=key), self.assertRaisesRegex(ValueError, error):
                analyse(self.folder)
        self.add_response("strip@0.0125")
        hold = self.inputs["response"][-1]
        hold[RESPONSE.index("inlet_x_n")] = .25
        hold[RESPONSE.index("transport_x_n")] -= .25
        self.write("response")
        with self.assertRaisesRegex(ValueError, "speed change"):
            analyse(self.folder)
        self.add_response("strip@0.01250")
        with self.assertRaisesRegex(ValueError, "Noncanonical strip depth"):
            analyse(self.folder)
        self.inputs["response"] = [row[:-7] for row in self.inputs["response"]]
        self.write("response")
        with self.assertRaisesRegex(ValueError, "39-column pressure response"):
            analyse(self.folder)

    def test_depth_comparison_checks_unchanged_ownership_and_physical_spacing(self):
        self.add_response("edge-strip")
        ref = self.folder/"reference"
        ref.mkdir()
        for src in self.folder.glob("*.csv"):
            shutil.copyfile(src, ref/src.name)
        self.add_response("edge-strip@0.0125")
        # The complete patch has wet length .0225 m. D=.0125 cuts the first
        # parent. Its two fine volumes put the first sample at .003125 m.
        with self.assertRaisesRegex(ValueError, "First sample"):
            compare(ref, [self.folder])
        rows = self.inputs["units"]
        full = next(r for r in rows if "strip" in r)
        full[UNITS.index("normal_distance_m")] = .003125
        self.write("units")
        study = compare(ref, [self.folder])
        self.assertAlmostEqual(study["reference"]["min_depth_m"], .1475)
        self.assertEqual(study["runs"][0]["strip_depth_m"], .0125)
        self.assertEqual(study["runs"][0]["hold_change"]["mean_force_x_n"], 0)
        with self.assertRaisesRegex(ValueError, "Repeated depth"):
            compare(ref, [self.folder, self.folder])
        self.add_response("strip@0.0125")
        with self.assertRaisesRegex(ValueError, "Changed grid"):
            compare(ref, [self.folder])
        self.add_response("edge-strip@0.18")
        with self.assertRaisesRegex(ValueError, "exceeds"):
            compare(ref, [self.folder])
        self.add_response("edge-strip@0.0125")
        # Preserve the total number of columns and patch areas. Swap the
        # component ownership on two patches with the same normal.
        for r in rows:
            if "strip-partial" in r:
                i, j = UNITS.index("strip_fraction_y"), UNITS.index("strip_fraction_z")
                r[i], r[j] = r[j], r[i]
        self.write("units")
        with self.assertRaisesRegex(ValueError, "Changed patch coverage"):
            compare(ref, [self.folder])

    def test_signed_force_means_reaction_and_energy(self):
        run = json.loads(json.dumps(analyse(self.folder), allow_nan=False))
        self.assertEqual(run["wall_strips"], 8)
        for name, factor in (("startup", 1.), ("hold", 4.)):
            w = run[name]
            self.assertAlmostEqual(w["mean_pressure_x_n"], .2552*factor)
            self.assertAlmostEqual(w["mean_applied_pressure_x_n"], .2552*factor-.0125)
            self.assertAlmostEqual(w["mean_shear_x_n"], .1995*factor)
            self.assertAlmostEqual(w["mean_force_x_n"], .4547*factor)
            self.assertAlmostEqual(w["mean_reaction_x_n"], .4547*factor-.0125)
            self.assertEqual(w["dissipation_j"], .5)
        self.assertEqual(run["startup"]["implicit_damping_j"], .046875)
        self.assertEqual(run["hold"]["implicit_damping_j"], .015625)
        self.assertEqual(run["startup"]["explicit_correction_j"], .125)
        cov = run["coverage"]
        self.assertAlmostEqual(cov["full_m2"]+cov["partial_m2"]+cov["fallback_m2"], 1.4198)
        self.assertEqual(cov["columns"], 4)
        self.assertAlmostEqual(cov["tangential_fraction"], (cov["full_m2"]+.25*cov["partial_m2"])/1.4198)

    def test_corrupt_or_mixed_exports(self):
        changes = [(name, "wall_strips", 4) for name in self.inputs]
        changes += [("history", "expanded", 1), ("history", "inlet_net_m3", 0),
                    ("budget", "integrated", 0), ("budget", "closure_x_ns", 1.),
                    ("budget", "solid_viscosity_x_ns", .0125), ("budget", "inlet_trace_x_ns", 1.),
                    ("viscous", "offset_z_cells", .25), ("viscous", "dt_s", .75),
                    ("viscous", "explicit_correction_j", 0.), ("viscous", "implicit_damping_j", -.015625),
                    ("viscous", "work_error_w", .1),
                    ("patches", "cell", 0), ("patches", "pressure_pa", 100.),
                    ("units", "time_s", .5), ("units", "strip_fraction_x", .5),
                    ("units", "wall_stencil", "strip"), ("units", "y_plus", "nan")]
        for name, key, value in changes:
            rows = self.inputs[name]
            col = rows[0].index(key)
            saved = rows[2][col]
            rows[2][col] = value
            self.write(name)
            with self.subTest(name=name, key=key), self.assertRaises(ValueError):
                analyse(self.folder)
            rows[2][col] = saved
            self.write(name)

    def test_missing_half_column_and_legacy_method_column(self):
        units = self.inputs["units"]
        patch = next(row for row in units if "strip-partial" in row)
        # Keep a legal partial stencil but let it claim an additional
        # half face that has no matching neighbour.
        col = next(units[0].index(k) for k in ("strip_fraction_y", "strip_fraction_z")
                   if patch[units[0].index(k)] == .5)
        patch[col] = 1.
        self.write("units")
        with self.assertRaisesRegex(ValueError, "column footprints"):
            analyse(self.folder)
        self.inputs["budget"][0] = ["planar" if k == "wall_strips" else k for k in LEDGER]
        self.write("budget")
        with self.assertRaisesRegex(ValueError, "strip columns"):
            analyse(self.folder)


if __name__ == "__main__":
    unittest.main()
