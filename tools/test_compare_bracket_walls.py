"""Analytic vector and geometry controls for the bracket comparison."""

import csv
import math
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from bracket_resolution import check_pair, study
from compare_bracket_walls import (
    FIELDS, OPEN, PERIODIC, STENCIL_FIELDS, UNIT_FIELDS, compare, read_history, read_snapshot,
    read_snapshot_with_method, read_wall,
)


def uniform_face(vector):
    # Synthetic constant field on the actual inner rectangle, clipped at h=0.1.
    rows = {}
    for j in range(4, 8):
        bottom, top = max(j / 10, .42), min((j + 1) / 10, .79)
        for k in range(2, 8):
            left, right = max(k / 10, .28), min((k + 1) / 10, .72)
            key = (.42, (bottom + top) / 2, (left + right) / 2, 1., 0., 0.)
            rows[key] = (top - bottom) * (right - left), vector
    return rows


class BracketWallTests(unittest.TestCase):
    def test_resolution_report_distinguishes_impulse_from_sample_spacing(self):
        rows = uniform_face((0., .002, 0.))
        rows[(.21, .5, .5, -1., 0., 0.)] = 1.4198 - .1628, (0., .0001, 0.)
        with TemporaryDirectory() as directory:
            def run(name, steps, spacing=.13, planar=False):
                path = Path(directory) / (name + ".csv")
                with path.open("w", encoding="utf-8", newline="") as out:
                    writer = csv.writer(out)
                    extra = STENCIL_FIELDS if planar else ()
                    writer.writerow(["time_s", "patch", *FIELDS, *UNIT_FIELDS, *extra])
                    for i, (key, (area, v)) in enumerate(rows.items()):
                        sample = (5, spacing) if key[3] == 1. else (1, .06)
                        metadata = (sample[1], "full", "") if planar else ()
                        writer.writerow([1, i, *key, area, *v, sample[0], 4, 5, sample[1], 1, 2, *metadata])
                with path.with_suffix(".history.csv").open("w", encoding="utf-8", newline="") as out:
                    writer = csv.writer(out)
                    writer.writerow(PERIODIC)
                    for i in range(1, steps + 1):
                        writer.writerow([i, i / steps, 1 / steps, .002, .001, 0, 0])
                return f"10={path}"

            first, second = run("full", 1), run("half", 2)
            result = study([first, second], vary_time=True)
            self.assertIn("3.000000 | +0.000% | 130.00000 | 2.00000 | +0.000%", result)
            with self.assertRaisesRegex(ValueError, "sample distance"):
                study([first, run("invalid", 2, .14)], vary_time=True)
            with self.assertRaisesRegex(ValueError, "same wall traction"):
                study([first, run("planar", 2, planar=True)], vary_time=True)
            with self.assertRaisesRegex(ValueError, "different grids"):
                study([first, second])

    def test_resolution_study_rejects_mixed_clocks_and_forcing(self):
        history = dict(time=[.25, 1.], dt=[.25, .75], transport=dict(inlet=[.025, .075]))
        base = (16, history)
        check_pair(base, (32, history), False)
        half = dict(time=[.5, 1.], dt=[.5, .5], transport=dict(inlet=[.05, .05]))
        check_pair(base, (16, half), True)
        with self.assertRaisesRegex(ValueError, "identical accepted"):
            check_pair(base, (32, half), False)
        with self.assertRaisesRegex(ValueError, "one grid"):
            check_pair(base, (32, half), True)
        with self.assertRaisesRegex(ValueError, "inlet speed"):
            check_pair(base, (32, dict(history, transport=dict(inlet=[.25, .75]))), False)
        with self.assertRaisesRegex(ValueError, "boundary conditions"):
            check_pair(base, (32, dict(time=[.25, 1.], dt=[.25, .75])), False)

    def test_y_plus_weights_split_patches_separately_from_peaks(self):
        sample = uniform_face((0., 1., 0.))
        key = next(iter(sample))
        area, vector = sample.pop(key)
        # Split the first bin into two differently sized patches.
        left = (*key[:2], key[2] - .005, *key[3:])
        right = (*key[:2], key[2] + .005, *key[3:])
        sample[left] = area / 4, vector
        sample[right] = 3 * area / 4, vector
        outer = (.21, .5, .5, -1., 0., 0.)
        sample[outer] = .4884, vector
        values = dict.fromkeys(sample, 2.)
        values[left], values[right], values[outer] = 8., 4., 10.
        result = compare(dict(reversed(list(sample.items()))), sample, 10, values)
        self.assertEqual(result["wholeYPeak"], 10.)
        self.assertEqual(result["innerYPeak"], 8.)
        self.assertAlmostEqual(result["innerYMean"], 2. + 3. * area / .1628)
        self.assertAlmostEqual(result["wholeYMean"], (result["innerYMean"] + 30.) / 4.)
        self.assertAlmostEqual(max(result["yPlus"]), 5.)
        self.assertAlmostEqual(min(result["yPlus"]), 2.)
        self.assertNotIn("yPlus", compare(sample, sample, 10))

    def test_wall_unit_columns_validate_and_propagate_missing_values(self):
        with TemporaryDirectory() as directory:
            path = Path(directory) / "units.csv"

            def load(columns, values, still=""):
                with path.open("w", encoding="utf-8", newline="") as out:
                    writer = csv.writer(out)
                    writer.writerow(["time_s", "patch", *FIELDS, *columns])
                    writer.writerow([1, 0, .21, .5, .5, -1, 0, 0, .7099, 0, 1, 0, *values])
                    writer.writerow([1, 1, .42, .5, .5, 1, 0, 0, .7099, 0, 0, 0,
                                     *([1, 2, 3, .1, 0, still] if columns else [])])
                return read_wall(path, 10, include_units=True)

            valid = [1, 2, 3, .1, 1, 2]
            self.assertIsNone(load((), [])[2])
            self.assertIsNone(load(UNIT_FIELDS, valid)[2])
            _, rows, units = load(UNIT_FIELDS, valid, still=0)
            self.assertEqual(sorted(units.values()), [0., 2.])
            self.assertEqual(read_wall(path), (1., rows))
            for fields in [UNIT_FIELDS[:-1], (*UNIT_FIELDS, "y_plus")]:
                with self.assertRaisesRegex(ValueError, "columns"):
                    load(fields, valid)
            for i, bad in [(0, -1), (1, 10), (2, .5), (3, 0), (3, math.nan),
                           (4, -1), (4, math.inf), (4, 0), (5, ""), (5, -1), (5, math.nan)]:
                invalid = valid.copy()
                invalid[i] = bad
                with self.assertRaisesRegex(ValueError, "wall-unit"):
                    load(UNIT_FIELDS, invalid)

    def test_planar_distance_uses_full_cell_for_geometry_and_blend_for_y_plus(self):
        with TemporaryDirectory() as directory:
            path = Path(directory) / "units.csv"

            def load(i=5, uniform=True):
                with path.open("w", encoding="utf-8", newline="") as out:
                    writer = csv.writer(out)
                    writer.writerow(["time_s", "patch", *FIELDS, *UNIT_FIELDS, *STENCIL_FIELDS])
                    # x=.55 is .13 from the inner wall, x=.45 is .03 from it.
                    writer.writerow([1, 0, .42, .5, .5, 1, 0, 0, .1628, 0, 1, 0,
                                     i, 4, 5, .055, 1, 2, .13, "blend", .75])
                    # On the outer wall the cut-cell centre is in the solid.
                    writer.writerow([1, 1, .21, .5, .5, -1, 0, 0, .4198, 0, 1, 0,
                                     1, 4, 5, .045, 1, 3, .06, "blend", .25])
                    writer.writerow([1, 2, .21, .6, .5, -1, 0, 0, .4, 0, 1, 0,
                                     1, 5, 5, .06, 1, 4, .06, "extrapolation", ""])
                    writer.writerow([1, 3, .21, .7, .5, -1, 0, 0, .4372, 0, 1, 0,
                                     1, 6, 5, .06, 1, 5, .06, "full", ""])
                return read_snapshot(path, 10, uniform=uniform)

            _, _, units, spacing = load()
            self.assertAlmostEqual(spacing, .055)
            self.assertEqual(sorted(units.values()), [2., 3., 4., 5.])
            self.assertIsNone(load(3, uniform=False)[3])  # Local indices on nested grids.
            with self.assertRaisesRegex(ValueError, "sample distance"):
                load(3)

    def test_average_blend_uses_the_wet_centroid(self):
        with TemporaryDirectory() as directory:
            path = Path(directory) / "units.csv"

            def load(distance=.058, weight=.8, method="average", stencil="blend"):
                with path.open("w", encoding="utf-8", newline="") as out:
                    writer = csv.writer(out)
                    writer.writerow(["time_s", "patch", *FIELDS, *UNIT_FIELDS, *STENCIL_FIELDS,
                                     "wall_method"])
                    # The wet part spans [.42,.5], so its centroid is .04
                    # from the wall. The next cell centre is .13 away.
                    writer.writerow([1, 0, .42, .5, .5, 1, 0, 0, .1628, 0, 1, 0,
                                     5, 4, 5, distance, 1, 2, .13, stencil, weight, method])
                    writer.writerow([1, 1, .21, .5, .5, -1, 0, 0, 1.257, 0, 1, 0,
                                     1, 4, 5, .06, 1, 3, .06, "full", "", "average"])
                return read_snapshot_with_method(path, 10, uniform=True)

            (_, _, _, spacing), method = load()
            self.assertEqual(method, "average")
            self.assertAlmostEqual(spacing, .058)
            with self.assertRaisesRegex(ValueError, "Effective distance disagrees"):
                load(distance=.05)  # Legacy centre distance with the same weight.
            with self.assertRaisesRegex(ValueError, "wet thickness"):
                load(weight=.75)
            with self.assertRaisesRegex(ValueError, "grid-aligned wall"):
                load(distance=.13, weight="", stencil="extrapolation")
            with self.assertRaisesRegex(ValueError, "Expected average wall method"):
                load(method="planar")

    def test_planar_columns_require_complete_consistent_stencils(self):
        with TemporaryDirectory() as directory:
            path = Path(directory) / "units.csv"
            fields = (*UNIT_FIELDS, *STENCIL_FIELDS)

            def load(metadata, columns=fields, distance=.13):
                with path.open("w", encoding="utf-8", newline="") as out:
                    writer = csv.writer(out)
                    writer.writerow(["time_s", "patch", *FIELDS, *columns])
                    writer.writerow([1, 0, .42, .5, .5, 1, 0, 0, 1.4198, 0, 1, 0,
                                     5, 4, 5, distance, 1, 2, *metadata])
                return read_wall(path, 10)

            for columns in (STENCIL_FIELDS, fields[:-1], (*fields, "wall_stencil")):
                with self.assertRaisesRegex(ValueError, "columns"):
                    load([.13, "full", ""], columns)
            for bad in ("", -1, 0, math.nan, math.inf, "bad"):
                with self.assertRaisesRegex(ValueError, "stencil"):
                    load([bad, "full", ""])
            for bad in ("", -1, 0, 1, 2, math.nan, math.inf, "bad"):
                with self.assertRaisesRegex(ValueError, "stencil"):
                    load([.13, "blend", bad], distance=.055)
            for metadata in ([.13, "full"], [.13, "full", "", ""], [.13, "unknown", ""],
                             [.13, "full", .3], [.13, "extrapolation", 0], [.14, "full", ""],
                             [.14, "extrapolation", ""], [.13, "blend", .75]):
                with self.assertRaisesRegex(ValueError, "stencil"):
                    load(metadata)

    def test_force_history_balances_intervals_and_marks_growth(self):
        with TemporaryDirectory() as directory:
            wall = Path(directory) / "run.csv"
            path = wall.with_suffix(".history.csv")
            header = "step,time_s,dt_s,pressure_x_n,viscous_x_n,reaction_x_n,expanded\n"
            first = "1,0.1,0.1,2,3,4,0\n"
            second = "2,0.3,0.2,3,-1,2,1\n"
            path.write_text(header + first + second, encoding="utf-8")
            result = read_history(wall, .3)
            self.assertAlmostEqual(result["impulse"], .9)
            self.assertEqual(result["expanded"], [False, True])
            self.assertEqual(result["transfers"], [])
            with self.assertRaisesRegex(ValueError, "snapshot"):
                read_history(wall, .4)
            with self.assertRaisesRegex(ValueError, "matching"):
                read_history(wall, .3, {"time": [.2, .3]})
            for bad in ("2,0.3,0.2,3,nan,2,1", "2,0.3,0.1,3,1,2,1",
                        "3,0.3,0.2,3,1,2,1", "2,0.3,0.2,3,1,2,9"):
                path.write_text(header + first + bad, encoding="utf-8")
                with self.assertRaises(ValueError):
                    read_history(wall, .3)

    def test_discrete_force_norm_and_time_integrated_pressure(self):
        with TemporaryDirectory() as directory:
            wall = Path(directory) / "run.csv"
            path = wall.with_suffix(".history.csv")
            header = "step,time_s,dt_s,pressure_x_n,viscous_x_n,reaction_x_n,expanded\n"

            def history(first, second, reference=None):
                path.write_text(header + f"1,0.1,0.1,{first},0,0\n2,0.3,0.2,{second},0,0\n",
                                encoding="utf-8")
                return read_history(wall, .3, reference)

            base = history("2,1", "3,1")
            result = history("4,0", "1,3", base)
            self.assertAlmostEqual(base["pressureImpulse"], .8)
            self.assertAlmostEqual(result["pressureImpulse"], .6)
            self.assertAlmostEqual(result["pressureChange"], -25.)
            self.assertAlmostEqual(result["forceL2"], 20.)
            self.assertAlmostEqual(result["pressureL2"], 100 * math.sqrt(8 / 13))
            self.assertAlmostEqual(result["viscousL2"], 100 * math.sqrt(5 / 2))
            self.assertAlmostEqual(result["viscousImpulse"], .6)
            self.assertAlmostEqual(result["viscousChange"], 100.)
            self.assertAlmostEqual(result["impulseChange"], 100 / 11)
            zero = history("0,0", "0,0")
            undefined = history("1,0", "1,0", zero)
            self.assertIsNone(undefined["forceL2"])
            self.assertIsNone(undefined["pressureChange"])
            self.assertIsNone(undefined["viscousChange"])
            self.assertIsNone(undefined["impulseChange"])
            self.assertIsNone(undefined["pressureL2"])
            self.assertIsNone(undefined["viscousL2"])

    def test_equal_total_loads_can_hide_opposite_component_errors(self):
        with TemporaryDirectory() as directory:
            wall = Path(directory) / "run.csv"
            path = wall.with_suffix(".history.csv")
            header = ",".join(OPEN) + "\n"
            path.write_text(header + "1,1,1,3,1,1,1,0,0\n", encoding="utf-8")
            base = read_history(wall, 1.)
            path.write_text(header + "1,1,1,2,2,1,1,0,0\n", encoding="utf-8")
            run = read_history(wall, 1., base)
            self.assertEqual(run["forceL2"], 0.)
            self.assertEqual(run["impulseChange"], 0.)
            self.assertAlmostEqual(run["pressureChange"], -100 / 3)
            self.assertEqual(run["viscousChange"], 100.)
            self.assertAlmostEqual(run["pressureL2"], 100 / 3)
            self.assertEqual(run["viscousL2"], 100.)

    def test_inlet_history_uses_actual_net_outlet_and_largest_step_error(self):
        with TemporaryDirectory() as directory:
            wall = Path(directory) / "open.csv"
            path = wall.with_suffix(".history.csv")
            header = ("step,time_s,dt_s,pressure_x_n,viscous_x_n,inlet_net_m3,"
                      "outlet_out_m3,outlet_backflow_m3,expanded\n")
            rows = "1,0.1,0.1,2,3,1,1.5,0.25,0\n2,0.3,0.2,3,-1,2,2.25,0.5,1\n"
            path.write_text(header + rows, encoding="utf-8")
            ref = read_history(wall, .3)
            self.assertNotIn("reaction", ref)
            self.assertNotIn("transfers", ref)
            self.assertEqual(ref["expanded"], [False, True])
            self.assertEqual(ref["transport"]["outlet"], [1.25, 1.75])
            self.assertEqual(ref["transport"]["balance"], [-.25, .25])
            self.assertEqual(ref["totals"], dict(inlet=3., outlet=3., backflow=.75, maxError=.25))
            self.assertAlmostEqual(ref["impulse"], .9)
            path.write_text(header + rows.replace("2,3,1,", "3,3,1,"), encoding="utf-8")
            run = read_history(wall, .3, ref)
            self.assertAlmostEqual(run["forceL2"], 100. / math.sqrt(29))
            self.assertAlmostEqual(run["pressureChange"], 12.5)

    def test_inlet_history_rejects_mixed_modes_and_malformed_transport(self):
        with TemporaryDirectory() as directory:
            wall = Path(directory) / "run.csv"
            path = wall.with_suffix(".history.csv")
            prefix = "step,time_s,dt_s,pressure_x_n,viscous_x_n,"
            columns = "inlet_net_m3,outlet_out_m3,outlet_backflow_m3,expanded"
            inlet = prefix + columns + "\n1,1,1,2,3,"
            periodic = prefix + "reaction_x_n,expanded\n1,1,1,2,3,5,0"
            valid = inlet + "1,1,0,0"
            for first, second in [(periodic, valid), (valid, periodic)]:
                path.write_text(first, encoding="utf-8")
                ref = read_history(wall, 1.)
                path.write_text(second, encoding="utf-8")
                with self.assertRaisesRegex(ValueError, "Cannot mix"):
                    read_history(wall, 1., ref)
            for values in ["-1,1,0,0", "1,-1,0,0", "1,0,-1,0", "1,nan,0,0", "1,1,inf,0",
                           "1e308,1,1e308,0", "1,1,0", "1,1,0,1,0"]:
                path.write_text(inlet + values, encoding="utf-8")
                with self.assertRaises(ValueError):
                    read_history(wall, 1.)
            path.write_text(valid.replace("expanded", "expanded,reaction_x_n") + ",1", encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "header"):
                read_history(wall, 1.)

    def test_signed_transfer_requires_growth_and_uses_accepted_dt(self):
        with TemporaryDirectory() as directory:
            wall = Path(directory) / "run.csv"
            path = wall.with_suffix(".history.csv")
            header = "step,time_s,dt_s,pressure_x_n,viscous_x_n,reaction_x_n,expanded,transfer_x_ns\n"
            first = "1,0.1,0.1,2,3,4,0,0\n"
            second = "2,0.3,0.2,3,-1,2,1,-0.25\n"
            path.write_text(header + first + second, encoding="utf-8")
            result = read_history(wall, .3)
            self.assertEqual(result["transfers"],
                             [dict(index=1, momentum=-.25, rate=-1.25)])
            for bad in ["0,1", "1,nan", "1,1e308", "1,"]:
                path.write_text(header + first + "2,0.3,0.2,3,-1,2," + bad, encoding="utf-8")
                with self.assertRaises(ValueError):
                    read_history(wall, .3)

    def test_rotated_vector_detected_at_unchanged_magnitude(self):
        reference = uniform_face((0., .003, .004))
        sample = uniform_face((0., -.004, .003))
        result = compare(reference, dict(reversed(list(sample.items()))), 10)
        self.assertAlmostEqual(result["l2"], 100 * math.sqrt(2))
        self.assertAlmostEqual(result["mean"], 5.)
        self.assertEqual(result["stress"], [5.] * 24)
        self.assertEqual(result["error"], [round(math.sqrt(50), 7)] * 24)

    def test_whole_surface_norm_includes_other_faces_with_area_weighting(self):
        reference = uniform_face((0., 1., 0.))
        sample = reference.copy()
        key = (.21, .5, .5, -1., 0., 0.)
        reference[key] = .4884, (0., 1., 0.)
        sample[key] = .4884, (0., 0., 0.)
        result = compare(reference, sample, 10)
        self.assertAlmostEqual(result["l2"], 100 * math.sqrt(.75))
        self.assertEqual(result["error"], [0.] * 24)

    def test_rejects_unmatched_patches_and_grid_spacing(self):
        ref = uniform_face((0., 1., 0.))
        with self.assertRaisesRegex(ValueError, "coverage"):
            compare(ref, ref, 11)
        other = ref.copy()
        key = next(iter(other))
        del other[key]
        with self.assertRaisesRegex(ValueError, "patches differ"):
            compare(ref, other, 10)
        other[key] = .1, (0., 1., 0.)
        with self.assertRaisesRegex(ValueError, "area changed"):
            compare(ref, other, 10)

    def test_rejects_nonfinite_time_mixed_time_and_duplicate_patches(self):
        with TemporaryDirectory() as directory:
            path = Path(directory) / "wall.csv"
            for t in (math.nan, .1, .2):
                with path.open("w", encoding="utf-8", newline="") as out:
                    writer = csv.writer(out)
                    writer.writerow(["time_s", "patch", *FIELDS])
                    for i, time in enumerate([.1, t]):
                        writer.writerow([time, i, .42, .5, .5, 1, 0, 0, .7099, 0, 1, 0])
                with self.assertRaisesRegex(ValueError, "inconsistent|ambiguous"):
                    read_wall(path)


if __name__ == "__main__":
    unittest.main()
