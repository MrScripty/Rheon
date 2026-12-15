"""Control-volume fixture with a physical inlet that changes grid ownership."""

import csv
import io
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from bracket_composite import BASE, BOUNDS, NESTED, study
from bracket_startup import read_budget
from compare_bracket_walls import OPEN


class CompositeTest(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.folder = Path(tmp.name)
        self.uniform = self.export(False)
        self.refined = self.export(True)

    def export(self, nested):
        stem = self.folder / ("child" if nested else "uniform")
        path = stem.with_suffix(".budget.csv")
        with path.open("w", newline="") as budget, stem.with_suffix(".history.csv").open("w", newline="") as history:
            header = (*BASE, *NESTED) if nested else BASE
            writer = csv.DictWriter(budget, fieldnames=header)
            writer.writeheader()
            loads = csv.writer(history)
            loads.writerow(OPEN)
            p = 0.
            # Unit cube, target 1/8 m/s, two ramp steps then hold.
            # First interval covers 1/4 of the inlet on the fine grid.
            for i in range(3):
                partial = nested and i == 0
                grow = int(nested and i == 1)
                transfer = grow / 32
                start, end = min(2, i)/16, min(2, i+1)/16
                half_mass = .75/16 + .25/32 if partial else 1/32
                prescribed = (end-start) * half_mass
                # Diagnostic interface impulses signed on the fluid.
                adv = .03125 if partial else 0.
                stress = -.015625 if partial else 0.
                reset = .0078125 if partial else 0.
                gap = adv + stress + reset
                # Two physical pressure planes, no normal viscous strain.
                # Net exterior pressure impulse is 1/16. Solid pressure
                # and shear impulses add up to 3/64.
                post = p + transfer + prescribed + 1/64 + gap
                t = (i+1)/4
                loads.writerow([i+1, t, .25, .125, .0625, start/4, start/4, 0, grow])
                row = dict.fromkeys(header, 0)
                row.update(step=i+1, time_s=t, dt_s=.25, target_m_s=.125, ramp_s=.5,
                           inlet_start_m_s=start, inlet_end_m_s=end,
                           inlet_pa=.5, inlet_center_pa=.5, outlet_pa=.25,
                           inlet_pressure_x_ns=.125, outlet_pressure_x_ns=-.0625,
                           pressure_x_n=.125, viscous_x_n=.0625, solid_pressure_x_ns=1/32,
                           solid_viscosity_x_ns=1/64, prescribed_change_x_ns=prescribed,
                           momentum_before_x_ns=p, momentum_after_x_ns=post,
                           residual_x_ns=gap, transport_residual_x_ns=adv,
                           viscosity_residual_x_ns=stress, pressure_residual_x_ns=reset,
                           operator_residual_x_ns=adv)
                if nested:
                    bounds = [0, 2, 2, 8, 6, 6] if partial else [0, 0, 0, 8, 8, 8]
                    row.update(zip(BOUNDS, bounds))
                    row.update(parent_edge=8, expanded=grow, transfer_x_ns=transfer,
                               momentum_after_transfer_x_ns=p+transfer,
                               interface_advection_x_ns=adv, interface_viscosity_x_ns=stress,
                               trace_reset_x_ns=reset, pressure_work_residual_j=.25 if partial else "")
                writer.writerow(row)
                p = post
        return ("Growing" if nested else "16") + "=" + str(path)

    def report(self, **options):
        return study([self.uniform], [self.refined], .5, **options)

    def change(self, row, key, value, name="child"):
        path = self.folder / (name + ".budget.csv")
        with path.open() as stream:
            records = list(csv.reader(stream))
        old = records[row][records[0].index(key)]
        records[row][records[0].index(key)] = value
        with path.open("w", newline="") as stream:
            csv.writer(stream).writerows(records)
        return old

    def test_average_requires_matching_uniform_and_nested_method(self):
        for name in ("child", "uniform"):
            for i in range(1, 4):
                self.change(i, "planar", 1, name)
        self.change(0, "planar", "averaged")
        with self.assertRaisesRegex(ValueError, "identical accepted clocks, wall methods"):
            self.report()
        self.change(0, "planar", "averaged", "uniform")
        self.assertIn("Growing | hold", self.report())

    def test_growth_removed_once_and_correct_half_mass_on_each_level(self):
        rows = list(csv.DictReader(io.StringIO(self.report(as_csv=True))))
        self.assertEqual(len(rows), 4)
        startup, hold = rows[2:]
        self.assertEqual(startup["case"], "Growing")
        self.assertEqual(startup["reference"], "Uniform 16³")
        self.assertEqual(startup["expansions"], "1")
        self.assertEqual(int(startup["peak_grid_cells"]), 8**3+16**3)
        self.assertEqual(int(startup["peak_composite_cells"]), 16**3)
        self.assertEqual(int(rows[0]["peak_grid_cells"]), 16**3)
        self.assertEqual(float(startup["peak_transfer_ns"]), 1/32)
        self.assertEqual(float(startup["mean_drag_n"]), 3/16)
        self.assertEqual(float(startup["mean_reaction_n"]), 3/16 - 3/64)
        self.assertEqual(float(startup["peak_closure_ns"]), 0.)
        self.assertEqual(float(startup["pressure_work_j"]), .25)
        self.assertEqual(startup["work_steps"], "1")
        self.assertEqual(hold["work_steps"], "0")
        self.assertEqual(hold["pressure_work_j"], "")
        self.assertIn("Growing | hold", self.report())

    def test_reject_inconsistent_physical_and_artificial_impulses(self):
        for row, key, value in [
                (1, "low_y", 1), (1, "low_z", .5), (1, "prescribed_change_x_ns", 0),
                (1, "interface_advection_x_ns", 0), (1, "interface_viscosity_x_ns", 0),
                (1, "trace_reset_x_ns", 0), (1, "pressure_work_residual_j", "nan"),
                (2, "expanded", 0), (2, "parent_edge", 16), (2, "transfer_x_ns", 0),
                (2, "momentum_after_transfer_x_ns", .5), (2, "transfer_closure_x_ns", .01),
                (2, "low_x", 2), (3, "pressure_feedback_x_ns", .125),
                (3, "pressure_work_residual_j", 0), (3, "momentum_before_x_ns", .75)]:
            with self.subTest(row=row, key=key):
                old = self.change(row, key, value)
                with self.assertRaises(ValueError):
                    self.report()
                self.change(row, key, old)

    def test_reference_and_export_contract(self):
        with self.assertRaisesRegex(ValueError, "refined run"):
            read_budget(self.folder / "child.budget.csv", {}, "full-cell", 8)
        with self.assertRaises(ValueError):
            study([self.uniform.replace("16=", "32=")], [self.refined], .5)
        with self.assertRaises(ValueError):
            study([self.uniform], [self.refined, self.refined], .5)
        with self.assertRaises(ValueError):
            study([self.uniform], [self.refined], .25)
        with self.assertRaises(ValueError):
            study([self.uniform], [self.refined.replace("Growing", "<script>")], .5)
        html = self.folder / "report.html"
        self.report(html=html)
        body = html.read_text()
        self.assertNotIn("__COMPOSITE_DATA__", body)
        self.assertNotIn(str(self.folder), body)
        self.assertIn("Growing", body)
        with self.assertRaises(FileExistsError):
            self.report(html=html)


if __name__ == "__main__":
    unittest.main()
