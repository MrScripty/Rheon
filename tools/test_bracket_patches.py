"""Independent clipping fixtures with known +X force and reconstruction terms."""

import csv
import io
import json
import math
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from bracket_patches import read_case, read_loads, study
from bracket_startup import BUDGET
from compare_bracket_walls import OPEN


def geometry(n, shift):
    # Cut each physical rectangle into cells. Split the caps along X, so
    # patches touching the reentrant corner need not align with the Y split.
    rectangles = [
        (0, -.21, .21, .79, .28, .72), (0, .42, .42, .79, .28, .72),
        (0, .79, .21, .42, .28, .72), (1, -.21, .21, .79, .28, .72),
        (1, .42, .42, .79, .28, .72), (1, .79, .21, .42, .28, .72),
    ]
    for z in (-.28, .72):
        rectangles += [(2, z, .21, .42, .21, .79), (2, z, .42, .79, .21, .42)]
    for axis, offset, a, b, c, d in rectangles:
        du, dv = (delta for k, delta in enumerate(shift) if k != axis)
        a, b, c, d = a+du, b+du, c+dv, d+dv
        plane = abs(offset) + shift[axis]
        for i in range(n):
            for j in range(n):
                lo, hi = max(i/n, a), min((i+1)/n, b)
                left, right = max(j/n, c), min((j+1)/n, d)
                if hi-lo < 1e-15 or right-left < 1e-15:
                    continue
                xyz = [(hi+lo)/2, (left+right)/2]
                xyz.insert(axis, plane)
                indices = [i, j]
                # Step a small distance from the surface into the fluid.
                indices.insert(axis, math.floor((plane + math.copysign(1e-13, offset))*n))
                cell = sum(index*n**k for k, index in enumerate(indices))
                area = [0., 0., 0.]
                area[axis] = math.copysign((hi-lo)*(right-left), offset)
                yield axis, offset, cell, xyz, area


class PatchTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.folder = Path(directory.name)
        self.small = self.case("small", 8)
        self.large = self.case("large", 10, scale=2.)

    def case(self, name, n, scale=1., planar=True, integrated=True, times=(.125, .5, .75, 1.),
             shift=(0., 0., 0.)):
        path = self.folder / (name + ".patches.csv")
        records = list(geometry(n, shift))
        upstream = math.floor((.21 + shift[0] - 1e-13)*n)
        with path.open("w", newline="") as p, \
                (self.folder / (name + ".history.csv")).open("w", newline="") as h, \
                (self.folder / (name + ".budget.csv")).open("w", newline="") as b:
            patches, history = csv.writer(p), csv.writer(h)
            fields = [*BUDGET, "integrated"]
            budget = csv.DictWriter(b, fields)
            budget.writeheader()
            history.writerow(OPEN)
            patches.writerow("step,time_s,dt_s,patch,cell,x_m,y_m,z_m,ax_m2,ay_m2,az_m2,"
                             "pressure_pa,cell_pressure_pa,shear_x_pa,shear_y_pa,shear_z_pa".split(","))
            previous = start = volume = 0.
            for step, t in enumerate(times, 1):
                dt = t - previous
                s = min(1., 2*t)
                end = s*s*(3-2*s)
                integral = .5*(s**3 - s**4/2) + max(0., t-.5)
                inlet = integral-volume if integrated else start*dt
                # Startup time-weighted amplitude is 1, hold is 4 for scale=1.
                amplitude = (-2, 2, 2, 6)[step-1] * scale
                for index, (axis, offset, cell, xyz, area) in enumerate(records):
                    centre = 2 + (amplitude if cell % n == upstream else 0)
                    wall = 2 + {(0, -.21): 3, (0, .42): 1}.get((axis, offset), 0)*amplitude
                    shear = {(2, -.28): 4, (1, .42): -1}.get((axis, offset), 0)*amplitude
                    patches.writerow([step, t, dt, index, cell, *xyz, *area, wall, centre, shear, 0, 0])
                # A common pressure cancels on a closed surface.
                pressure = (.2552*3 - .1628)*amplitude
                viscosity = (.1995*4 - .1628)*amplitude
                history.writerow([step, t, dt, pressure, viscosity, inlet, inlet, 0., 0])
                change = (end-start)/(2*n)
                row = dict.fromkeys(fields, 0.)
                row.update(step=step, time_s=t, dt_s=dt, target_m_s=1., ramp_s=.5,
                           integrated=int(integrated), planar=int(planar), inlet_start_m_s=start,
                           inlet_end_m_s=end, pressure_x_n=pressure, viscous_x_n=viscosity,
                           solid_pressure_x_ns=pressure*dt, solid_viscosity_x_ns=viscosity*dt,
                           prescribed_change_x_ns=change, transport_x_ns=(pressure+viscosity)*dt-change)
                budget.writerow(row)
                previous, start, volume = t, end, integral
        return f"{n}={path}"

    def test_average_ledger_is_distinct_from_planar(self):
        for name in ("small", "large"):
            budget = self.folder / (name + ".budget.csv")
            budget.write_text(budget.read_text().replace("planar", "averaged"))
            if name == "small":
                with self.assertRaisesRegex(ValueError, "matching wall methods"):
                    study([self.small, self.large], .5)
        self.assertIn("· average ·", study([self.small, self.large], .5))
        report = self.folder / "average.html"
        study([self.small, self.large], .5, html=report)
        source = report.read_text(encoding="utf-8")
        data = json.loads(source.split('type="application/json">')[1].split("</script>")[0])
        self.assertEqual({r["wall"] for r in data}, {"average"})
        self.assertIn('average:"Averaged"', source)

    def test_exact_face_contributions_and_interval_weighting(self):
        rows = list(csv.DictReader(io.StringIO(study([self.small, self.large], .5, as_csv=True))))
        self.assertEqual(len(rows), 18)
        for window, factor in (("startup", 1), ("hold", 4)):
            faces = {r["face"]: r for r in rows if r["window"] == window}
            self.assertEqual(len(faces), 9)
            self.assertAlmostEqual(float(faces["Total"]["area_m2"]), 1.4198)
            for name, component, value in [
                ("−X 0.21", "cell_pressure", .2552), ("−X 0.21", "reconstruction", .5104),
                ("+X 0.42", "pressure", -.1628), ("+X 0.79", "pressure", 0.),
                ("+Y 0.42", "viscous", -.1628), ("−Z 0.28", "drag", .798),
                ("Total", "pressure", .6028), ("Total", "viscous", .6352),
                ("Total", "reconstruction", .3476), ("Total", "drag", 1.238),
            ]:
                self.assertAlmostEqual(float(faces[name][f"delta_{component}_x_n"]), value*factor)
            self.assertAlmostEqual(float(faces["Total"]["first_drag_x_n"]), 1.238*factor)
            self.assertAlmostEqual(float(faces["Total"]["second_drag_x_n"]), 2.476*factor)
        report = study([self.large, self.small], .5)
        self.assertIn("10³ → 8³", report)
        self.assertIn("| Total | 1.4198 | 2476 | 1238 |", report)
        self.assertIn("| -4952 |", report)

    def test_offline_report_embeds_both_windows_and_preserves_existing_files(self):
        path = self.folder / "face-report.html"
        specs = [self.small, self.large]
        study(specs, .5, html=path)
        source = path.read_text(encoding="utf-8")
        self.assertNotIn("__PATCH_DATA__", source)
        self.assertNotIn(str(self.folder), source)
        block = source.split('type="application/json">')[1].split("</script>")[0]
        self.assertFalse(set("<>&").intersection(block))
        data = json.loads(block)
        self.assertEqual(len(data), 18)
        self.assertEqual(data[0]["face"], "−X 0.21")
        self.assertEqual(data[8]["window"], "startup")
        self.assertEqual(data[17]["window"], "hold")
        self.assertEqual(data[17]["face"], "Total")
        self.assertAlmostEqual(data[17]["delta_reconstruction_x_n"], 4*.3476)
        with self.assertRaisesRegex(ValueError, "one report format"):
            study(specs, .5, as_csv=True, html=path)
        with self.assertRaises(FileExistsError):
            study(specs, .5, html=path)
        self.assertEqual(path.read_text(encoding="utf-8"), source)

    def test_translations_preserve_canonical_loads_and_publish_world_geometry(self):
        expected = read_loads(read_case(self.small, .5))
        for n, shift in [
            (8, (.04, -.045, .03)),  # −X, inner +Y and +Z on grid planes
            (10, (-.01, .08, -.08)),  # −X and −Z on the low side of grid planes
            (96, (1/192, -.0037, 69/96-.72)),  # +Z on a non-dyadic grid
        ]:
            with self.subTest(edge=n, shift=shift):
                spec = self.case("translated", n, times=(.125, .5, .75), shift=shift)
                patches = []
                steps = read_loads(read_case(spec, .5), shift=shift, geometry=patches)
                self.assertEqual(len(steps), 3)
                for actual, reference in zip(steps, expected):
                    self.assertEqual(actual.keys(), reference.keys())
                    for name, terms in actual.items():
                        for a, b in zip(terms, reference[name]):
                            self.assertAlmostEqual(a, b, places=12)
                original = list(geometry(n, shift))
                self.assertEqual(len(patches), len(original))
                for patch, (axis, offset, cell, xyz, vector) in zip(patches, original):
                    label = ("−" if offset < 0 else "+") + "XYZ"[axis] + f" {abs(offset):.2f}"
                    self.assertEqual(patch, (cell, tuple(xyz+vector), label, axis, abs(vector[axis])))

    def test_invalid_shifts_and_false_declarations_leave_geometry_unpublished(self):
        shift = (.003, -.004, .005)
        spec = self.case("shifted", 8, shift=shift)
        case = read_case(spec, .5)
        for bad in [None, (), (.1,), (0., 0., 0., 0.), (math.inf, 0., 0.), (0., math.nan, 0.),
                    (.21, 0., 0.), (0., -.21, 0.), (0., 0., .28), (0., math.nextafter(.21, 0.), 0.),
                    ("0", 0, 0), (False, 0, 0)]:
            with self.subTest(shift=bad), self.assertRaisesRegex(ValueError, "finite shifts"):
                read_loads(case, shift=bad)
        for d in range(3):
            wrong = list(shift)
            wrong[d] += 1e-6
            patches = []
            with self.subTest(axis=d), self.assertRaisesRegex(ValueError, "bracket face"):
                read_loads(case, shift=wrong, geometry=patches)
            self.assertEqual(patches, [])
        with self.assertRaisesRegex(ValueError, "empty geometry list"):
            read_loads(case, shift=shift, geometry=[None])
        # The original CLI deliberately expects unshifted data.
        with self.assertRaisesRegex(ValueError, "bracket face"):
            study([spec, self.large], .5)

    def test_translated_grid_plane_requires_the_wet_side_cell(self):
        shift = (.04, 0., 0.)
        spec = self.case("aligned", 8, shift=shift)
        case = read_case(spec, .5)
        with case.path.open(newline="") as source:
            rows = list(csv.reader(source))
        # The upstream normal is −X at x = 0.25. Both cells touch the
        # plane, but only i = 1 lies outside the bracket.
        self.assertEqual(int(rows[1][4]) % 8, 1)
        rows[1][4] = str(int(rows[1][4]) + 1)
        with case.path.open("w", newline="") as output:
            csv.writer(output).writerows(rows)
        with self.assertRaisesRegex(ValueError, "grid cell disagree"):
            read_loads(case, shift=shift)

    def test_incompatible_controls_and_clocks(self):
        for case, message in [
            (self.small, "different grid"),
            (self.case("wall", 10, planar=False), "matching wall"),
            (self.case("rule", 10, integrated=False), "matching wall"),
            (self.case("clock", 10, times=(.25, .5, .75, 1.)), "identical accepted"),
            (self.large.replace("10=", "12="), "prescribed_change"),
        ]:
            with self.subTest(case=case), self.assertRaisesRegex(ValueError, message):
                study([self.small, case], .5)
        for split in (0., .125, .3, 1., math.inf, math.nan):
            with self.subTest(split=split), self.assertRaises(ValueError):
                study([self.small, self.large], split)

    def test_invalid_patch_data(self):
        path = self.folder / "small.patches.csv"
        with path.open(newline="") as source:
            rows = list(csv.reader(source))
        header = rows[0]
        second = next(i for i, row in enumerate(rows) if row[0] == "2")
        first_y = next(i for i, row in enumerate(rows[1:], 1) if float(row[9]))
        shared = next(i for i in range(2, second) if rows[i][4] == rows[1][4])
        for index, field, value, error in [
            (0, "ax_m2", "bad", "interval patch header"),
            (1, "step", "3", "step sequence"),
            (1, "patch", "1", "patch row or sequence"),
            (1, "time_s", "0.1", "clock"),
            (1, "dt_s", "0.1", "clock"),
            (1, "cell", "0", "grid cell"),
            (1, "x_m", ".31", "bracket face"),
            (1, "y_m", "NaN", "Nonfinite geometry"),
            (1, "ax_m2", "-.0005", "invalid area"),
            (1, "az_m2", ".01", "axis-aligned"),
            (1, "shear_x_pa", "1.", "tangential shear"),
            (1, "pressure_pa", "inf", "Invalid pressure"),
            (1, "cell_pressure_pa", "inf", "Invalid pressure"),
            (shared, "cell_pressure_pa", "99.", "Inconsistent cell pressure"),
            (1, "pressure_pa", "77", "pressure force disagrees"),
            (first_y, "shear_x_pa", "77", "viscous force disagrees"),
            (second, "ax_m2", "-.0005", "geometry changed"),
        ]:
            modified = rows[index].copy()
            modified[header.index(field)] = value
            with path.open("w", newline="") as output:
                csv.writer(output).writerows([*rows[:index], modified, *rows[index+1:]])
            with self.subTest(field=field), self.assertRaisesRegex(ValueError, error):
                study([self.small, self.large], .5)
        for truncated, error in [(rows[:-1], "incomplete patches"), (rows[:second], "accepted history")]:
            with path.open("w", newline="") as output:
                csv.writer(output).writerows(truncated)
            with self.assertRaisesRegex(ValueError, error):
                study([self.small, self.large], .5)
        # Correct face total with two different patches assigned each other's
        # area still violates clipping, even if their tractions are identical.
        self.assertNotEqual(rows[1][8], rows[2][8])
        rows[1][8], rows[2][8] = rows[2][8], rows[1][8]
        with path.open("w", newline="") as output:
            csv.writer(output).writerows(rows)
        with self.assertRaisesRegex(ValueError, "invalid area"):
            study([self.small, self.large], .5)


if __name__ == "__main__":
    unittest.main()
