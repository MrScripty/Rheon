"""Check signed force, impulse and area partitions on a translated bracket."""

import json
import unittest

from bracket_regions import HEADER, analyse
from test_bracket_response import ResponseFixture


class RegionTests(ResponseFixture, unittest.TestCase):
    def regions(self, method="strip", duration=.012):
        self.fixture(method, duration)
        # Uniform signed traction per orientation. Both normal signs
        # together carry .5104, .5104 and .399 square metres respectively.
        amplitudes = (-2., 2., 2., 6.)
        for patch in self.data["patches"][1:]:
            a = amplitudes[patch[0]-1]
            ax, ay = patch[8:10]
            patch[13:16] = (2*a if ay else 0., -a if ax else 0., a if ay else 0.)
        self.data["regions"] = [HEADER]
        ledger = self.data["budget"][0]
        for step, a in enumerate(amplitudes, 1):
            response = self.data["response"][step]
            shear = 2*a*.5104
            self.data["history"][step][4] = shear
            b = self.data["budget"][step]
            b[ledger.index("viscous_x_n")] = shear
            for k in ("solid_viscosity_x_ns", "transport_x_ns", "dual_exterior_x_ns"):
                b[ledger.index(k)] += shear*response[2]

            margin = 1/64 if method.partition("@")[0] in ("strip", "strip-forced") else 0.
            for normal, area in [("x", 1.0208), ("y", 1.0208), ("z", .798)]:
                for name, part in [("refined", 3/64), ("edge", .1), ("margin", margin),
                                   ("conflict", 2/64), ("other", area-5/64-.1-margin)]:
                    sx = a*part if normal == "y" else 0.
                    sy = -.5*a*part if normal == "x" else 0.
                    pressure = {("y", "refined"): .25*a, ("x", "edge"): -.125*a,
                                ("x", "conflict"): .0625*a}.get((normal, name), 0.)
                    self.data["regions"].append([*response[:9], normal, name, part, sx, sy,
                                                 .5*sx, pressure])
        for name in self.data:
            self.write(name)

    def test_weighted_signed_contributions_with_two_tangents_per_wall(self):
        for method in ("strip", "edge-strip", "tapered-strip@0.0125", "tapered-strip-forced@0.0125"):
            self.regions(method)
            result = json.loads(json.dumps(analyse(self.folder), allow_nan=False))
            self.assertEqual(result["wall_method"], method)
            self.assertEqual(result["area_basis"], "tangential_component")
            self.assertEqual(result["offset_cells"], [.25, -.5, .125])
            for label, scale in [("startup", 1.), ("hold", 4.)]:
                w = result[label]
                self.assertEqual(w["steps"], 2)
                self.assertAlmostEqual(w["duration_s"], .006)
                self.assertAlmostEqual(w["total"]["area_m2"], 2*1.4198)
                self.assertAlmostEqual(w["total"]["mean_pressure_n"], .1875*scale)
                self.assertAlmostEqual(w["by_region"]["edge"]["pressure_impulse_ns"], -.125*scale*.006)
                self.assertAlmostEqual(w["by_region"]["margin"]["area_m2"], 3/64 if method == "strip" else 0.)
                y = w["by_normal"]["y"]
                self.assertAlmostEqual(y["refined"]["mean_pressure_n"], .25*scale)
                self.assertAlmostEqual(y["total"]["mean_shear_n"]["x"], 1.0208*scale)
                self.assertAlmostEqual(y["other"]["shear_impulse_ns"]["z"],
                                       .5*scale*.006*y["other"]["area_m2"])
                self.assertAlmostEqual(w["total"]["mean_shear_n"]["y"], -.5104*scale)

    def test_depth_labels_match_every_response_and_preserve_margin_policy(self):
        for method in ("strip", "edge-strip", "strip-forced", "edge-strip-forced"):
            self.regions(method)
            expected = analyse(self.folder)
            self.assertNotIn("strip_depth_m", expected)
            label = method+"@0.0125"
            self.regions(label)
            self.assertEqual(analyse(self.folder), dict(expected, wall_method=label, strip_depth_m=.0125))
            for wrong in (method, method+"@0.012", method+"@0.01250"):
                self.data["regions"][-1][HEADER.index("wall_method")] = wrong
                self.write("regions")
                with self.subTest(label=wrong), self.assertRaisesRegex(ValueError, "Wrong wall method"):
                    analyse(self.folder)
        for method in ("edge-strip", "edge-strip-forced", "tapered-strip", "tapered-strip-forced"):
            self.regions(method+"@0.0125")
            self.data["regions"][3][HEADER.index("area_m2")] = 1/64
            self.write("regions")
            with self.assertRaisesRegex(ValueError, method.removesuffix("-forced")+" margin"):
                analyse(self.folder)

    def test_region_metadata_and_partition_checks(self):
        self.regions("edge-strip")
        rows = self.data["regions"]
        for i, key, value, error in [
            (1, "time_s", .1, "Clock"), (2, "offset_x_cells", 0., "placement"),
            (1, "wall_strips", 16, "Clock"), (1, "wall_method", "strip", "wall method"),
            (2, "region", "margin", "Expected wall region"), (6, "normal", "z", "Expected wall region"),
            (1, "area_m2", -1., "Negative"), (2, "area_m2", .01, "component area"),
            (3, "area_m2", 1/64, "edge-strip margin"), (4, "area_m2", .01, "footprints"),
            (3, "pressure_n", .01, "empty wall region"), (1, "shear_x_n", .2, "tangential"),
            (7, "shear_z_n", .5, "shear_z_n"), (1, "pressure_n", .05, "refined pressure"),
            (2, "pressure_n", .05, "fallback pressure"), (4, "shear_y_n", "nan", "Nonfinite"),
            (32, "area_m2", .02, "changing area"),
        ]:
            j = HEADER.index(key)
            old, rows[i][j] = rows[i][j], value
            self.write("regions")
            with self.subTest(row=i, field=key), self.assertRaisesRegex(ValueError, error):
                analyse(self.folder)
            rows[i][j] = old

    def test_totals_alone_do_not_prove_shear_by_normal_or_pressure_split(self):
        for key, i, j, expected in [("shear_y_n", 2, 12, "shear_y_n"),
                                    ("pressure_n", 6, 7, "refined pressure")]:
            self.regions()
            rows = self.data["regions"]
            rows[i][HEADER.index(key)] += .125
            rows[j][HEADER.index(key)] -= .125
            self.write("regions")
            with self.assertRaisesRegex(ValueError, expected):
                analyse(self.folder)

    def test_incomplete_or_unsupported_runs(self):
        self.regions(duration=1.)
        with self.assertRaisesRegex(ValueError, "6 ms ramp"):
            analyse(self.folder)
        self.fixture("planar")
        with self.assertRaisesRegex(ValueError, "require a strip"):
            analyse(self.folder)
        self.regions()
        rows = self.data["regions"]
        rows.append(rows[-1])
        self.write("regions")
        with self.assertRaisesRegex(ValueError, "Trailing"):
            analyse(self.folder)
        del rows[-2:]
        self.write("regions")
        with self.assertRaisesRegex(ValueError, "Missing"):
            analyse(self.folder)


if __name__ == "__main__":
    unittest.main()
