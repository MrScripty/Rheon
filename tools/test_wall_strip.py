"""Independent continuum checks and sparse measured wall-strip CSV fixtures."""

import csv
import io
import json
import math
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from wall_strip import analyse, main, reference, table


def integrate(function, end, n=1024):
    h = end/n
    interior = math.fsum((4 if i % 2 else 2)*function(i*h) for i in range(1, n))
    return h/3 * (function(0.) + interior + function(end))


class ReferenceTests(unittest.TestCase):
    def test_integrate_the_ramp_acceleration_against_the_impulse_kernel(self):
        # t = R(1-x²) resolves the square root at the end of the ramp.
        def cumulative(end):
            def integrand(x):
                t = .006*(1-x*x)
                acceleration = .1*6*(t/.006)*(1-t/.006)/.006
                kernel = .002*math.sqrt((end-t)/(.001*math.pi))
                return .012*x * acceleration * kernel

            return integrate(integrand, 1.)

        start = cumulative(.006)
        hold = cumulative(.012) - start
        self.assertAlmostEqual(reference("ramp", .5)[0], start/.006, delta=1e-12)
        self.assertAlmostEqual(reference("hold", .5)[0], hold/.006, delta=1e-12)

    def test_integrate_half_space_momentum_deficit_and_sample_wall_gradient(self):
        # u = erf(y / L) for a suddenly imposed stationary wall, U = 1.
        end = .0125
        length = 2*math.sqrt(.01*end)
        lost = integrate(lambda y: 2*math.erfc(y/length), 10*length, n=4096)
        mean, endpoint, bulk = reference("impulse", .5)
        self.assertAlmostEqual(mean*end, lost, delta=2e-13)
        self.assertAlmostEqual(endpoint, .02*math.erf(1e-8/length)/1e-8, delta=1e-12)
        self.assertIsNone(bulk)

    def test_bulk_speed_from_one_sided_parabola(self):
        height = .47

        def speed(y):
            return 5*y*(2*height-y)

        mean, endpoint, bulk = reference("steady", height)
        self.assertAlmostEqual(bulk, integrate(speed, height)/height)
        self.assertAlmostEqual(endpoint, .02*(4*speed(height/2)-speed(height))/height)
        self.assertEqual(mean, endpoint)


HEADER = ("case,method,edge,wet,split,steps,mean_pa,endpoint_pa,bulk_m_s,"
          "momentum_error_pa_s,energy_error_j_m2")


def sample(**changes):
    row = dict(case="ramp", method="strip", edge=96, wet=.16, split=8, steps=12,
               mean_pa=.03, endpoint_pa=.04, bulk_m_s=.09,
               momentum_error_pa_s=1e-14, energy_error_j_m2=1e-15)
    return dict(row, **changes)


class MeasurementTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.path = Path(directory.name) / "measured.csv"

    def write(self, *rows):
        with self.path.open("w", newline="") as stream:
            writer = csv.DictWriter(stream, fieldnames=HEADER.split(","))
            writer.writeheader()
            writer.writerows(rows)

    def test_mixed_cases_and_wet_dependent_height(self):
        self.write(sample(case="steady", wet=.25, steps=9),
                   sample(case="steady", wet=.25, steps=18),
                   sample(case="impulse", steps=7),
                   sample(case="hold", method="planar", split=0))
        steady, repeated, impulse, hold = analyse(self.path)
        height = 47.25/96
        self.assertEqual(steady["height_m"], height)
        self.assertAlmostEqual(steady["exact_endpoint_pa"], .2*height)
        self.assertAlmostEqual(steady["bulk_error"], .09/(.2*height**2/.06)-1)
        for name in ("dt_s", "previous_steps", "bulk_step_change"):
            self.assertIsNone(repeated[name])
        self.assertEqual(impulse["dt_s"], .0125/7)
        self.assertIsNotNone(impulse["endpoint_error"])
        self.assertIsNone(impulse["bulk_error"])
        self.assertEqual(hold["dt_s"], .001)
        self.assertIsNone(hold["endpoint_error"])
        self.assertIsNone(hold["planar_mean_error"])

    def test_clock_pairs_match_identical_columns_and_alignment_spans_match_clocks(self):
        # Planar value measured in the Rust ramp.rs 96³ wet=0.16 test.
        self.write(sample(steps=48, mean_pa=.032), sample(steps=12, mean_pa=.030),
                   sample(steps=24, mean_pa=.031), sample(steps=24, wet=.88, mean_pa=.029),
                   sample(steps=24, split=16), sample(steps=24, edge=128), sample(case="hold"),
                   sample(method="planar", split=0, mean_pa=.011373018216216))
        rows = analyse(self.path)
        fine, coarse, mid, offset, other_split, other_edge, hold, planar = rows
        exact = .031588036523
        self.assertEqual(fine["previous_steps"], 24)
        self.assertEqual(mid["previous_steps"], 12)
        self.assertAlmostEqual(fine["mean_step_change"], .001/exact)
        self.assertAlmostEqual(mid["mean_error_span"], .002/exact)
        self.assertEqual(offset["alignment_count"], 2)
        self.assertEqual(coarse["planar_mean_error"], planar["mean_error"])
        self.assertAlmostEqual(coarse["planar_mean_error"], .011373018216216/exact-1)
        for row in (offset, other_split, other_edge, hold):
            self.assertIsNone(row["previous_steps"])
            self.assertIsNone(row["planar_mean_error"])
        self.assertIsNone(coarse["mean_error_span"])
        self.assertIn("Ramp · mean shear", table(rows))

    def test_csv_and_html_retain_numbers_and_missing_comparisons(self):
        self.write(sample(), sample(case="impulse"))
        page = self.path.with_suffix(".html")
        output = io.StringIO()
        args = ["wall_strip.py", str(self.path), "--csv", "--html", str(page)]
        with patch("sys.argv", args), patch("sys.stdout", output):
            main()
        records = list(csv.DictReader(io.StringIO(output.getvalue())))
        self.assertEqual(records[0]["exact_endpoint_pa"], "")
        self.assertAlmostEqual(float(records[0]["mean_error"]), .03/.031588036523-1)
        html = page.read_text(encoding="utf-8")
        data = html.split('type="application/json">')[1].split('</script>')[0]
        self.assertEqual(json.loads(data), analyse(self.path))

    def test_reject_ambiguous_or_invalid_measurements(self):
        for changes in (dict(case="unknown"), dict(method="unknown"), dict(method="planar"),
                        dict(wet=0), dict(wet=1.1), dict(edge=12), dict(edge=95),
                        dict(split=0), dict(split=33), dict(steps=0), dict(steps=7),
                        dict(mean_pa="NaN"), dict(bulk_m_s="inf"), dict(energy_error_j_m2=-1)):
            self.write(sample(**changes))
            with self.subTest(changes=changes), self.assertRaisesRegex(ValueError, "line 2"):
                analyse(self.path)
        self.write(sample(), sample())
        with self.assertRaisesRegex(ValueError, "Duplicate"):
            analyse(self.path)
        self.write()
        with self.assertRaisesRegex(ValueError, "no measurements"):
            analyse(self.path)
        self.path.write_text("case,method\nramp,strip\n", encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "header"):
            analyse(self.path)


if __name__ == "__main__":
    unittest.main()
