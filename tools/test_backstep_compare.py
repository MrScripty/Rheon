"""Independent analytic checks for separated-flow comparison metrics."""

from types import SimpleNamespace
import unittest

import backstep_compare as comparison
import backstep_reference as data


class BackstepTests(unittest.TestCase):
    def test_interpolate_each_wall_without_smoothing_joins(self):
        f = comparison.sampler(
            ((-1.0, 1.0), (0.0, 2.0), (0.0, 4.0), (1.0, 6.0), (1.0, 10.0), (2.0, 8.0)),
            wall=True,
        )
        self.assertEqual(
            [f(q) for q in (-0.5, 0.5, 1.0, 1.5, 2.0)], [1.5, 5.0, 8.0, 9.0, 8.0]
        )
        for q in (-2.0, 0.0, 3.0, float("nan")):
            with self.assertRaises(ValueError):
                f(q)
        with self.assertRaises(ValueError):
            comparison.sampler(((-1.0, 1.0), (1.0, 2.0)), wall=True)(-0.3)
        for values in [((1, 1), (0, 2)), ((1, 1), (1, 2)), ((0, 1), (1, float("inf")))]:
            with self.assertRaises(ValueError):
                comparison.sampler(values)

    def test_main_reversal_separate_from_upstream_and_corner(self):
        trace = (
            (-1.0, -10.0),
            (0.1, -1.0),
            (0.5, 1.0),
            (3.0, -4.0),
            (6.0, -1.0),
            (8.0, 3.0),
        )
        self.assertEqual(comparison.reattachment(trace), (6.5, 2.0))
        self.assertEqual(
            comparison.reattachment(trace[:-1] + ((7.0, 0.0), (8.0, 1.0))), (7.0, 2.0)
        )
        for tail in [
            (),
            ((7.0, 0.0),),
            ((7.0, 0.0), (8.0, 0.0), (9.0, 1.0)),
            ((7.0, float("nan")),),
        ]:
            with self.assertRaises(ValueError):
                comparison.reattachment(trace[:-1] + tail)

    def test_profiles_retain_shear_sign_and_pressure_has_one_anchor(self):
        measured = SimpleNamespace(
            friction=[
                data.Friction(1.0, -0.002, 0.0002),
                data.Friction(9.0, 0.0015, 0.0002),
            ],
            bottom=[
                data.Pressure(-1.0, 0.1, 0.9),
                data.Pressure(3.0, 0.3, 1.1),
                data.Pressure(4.0, 0, 0.8),
            ],
            profiles={1: [SimpleNamespace(y=0.5, u=0.25, uv=-0.003)]},
        )
        predicted = SimpleNamespace(
            cf=[(1.0, -0.002), (9.0, 0.001)],
            cp=[(-1.0, 5.1), (3.0, 5.4), (4.0, 5.0)],
            u={1: [(0.0, 0.0), (1.0, 0.5)]},
            uv={1: [(0.0, -0.002), (1.0, -0.004)]},
        )
        xr, cf, cp, u, uv = comparison.compare(measured, predicted)
        self.assertAlmostEqual(xr["reattachment"], 1.0 + 16 / 3)
        self.assertEqual(xr["within_reported_error"], 1)
        self.assertEqual(cf["within_reported_error"], 1)
        self.assertAlmostEqual(cf["mean_bias"], -0.00025)
        self.assertEqual(cp["count"], 2)
        self.assertAlmostEqual(cp["mean_bias"], 0.05)
        self.assertAlmostEqual(cp["rms"], 0.1 / 2**0.5)
        self.assertAlmostEqual(u["rms"], 0.0)
        self.assertAlmostEqual(uv["rms"], 0.0)
        predicted.cp = [(x, p - 3.0) for x, p in predicted.cp]
        self.assertEqual(comparison.compare(measured, predicted)[2], cp)


if __name__ == "__main__":
    unittest.main()
