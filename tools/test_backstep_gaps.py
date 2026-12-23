"""Independent area controls for the unmeasured 2DBFS inlet wall gaps."""

from contextlib import redirect_stderr, redirect_stdout
import csv
import io
import math
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import backstep_inlet as step


# Synthetic measurements use the experimental gap widths but deliberately
# different speeds at the two ends of the measured interval.
POINTS = (
    SimpleNamespace(y=1.1, u=0.75, v=0.02, uu=0.05, vv=0.03),
    SimpleNamespace(y=4.25, u=1.2, v=-0.013, uu=0.007, vv=0.005),
    SimpleNamespace(y=8.2, u=0.9, v=0.008, uu=0.024, vv=0.017),
)
REFERENCE = SimpleNamespace(profiles={-4: POINTS})
STRAIGHT = (0.1 * 0.75 + 3.15 * 1.95 + 3.95 * 2.1 + 0.8 * 0.9) / 2
EARLY = (0.1, 0.8)
LATE = (0.2, 0.9)


def area(distance, width, speed, knot):
    """Integrated departure from a straight wall ramp up to a given distance.

    The difference is a triangle of height speed * (f - t). Integrate
    the near-wall triangle or subtract the remaining far-side triangle.
    """
    if knot is None:
        return 0.0
    t, f = knot
    s = min(1.0, max(0.0, distance / width))
    fraction = s**2 / t if s <= t else 1 - (1 - s) ** 2 / (1 - t)
    return width * speed * (f - t) * fraction / 2


def slabs(n, grading, **options):
    if grading is None:
        return [
            (r.j, r.j / n, (r.j + 1) / n, *r[2:])
            for r in step.inlet(REFERENCE, n, 0.1, **options)
        ]
    return step.graded_inlet(REFERENCE, n, 0.1, grading, **options)


def discharge(rows):
    return math.fsum((high - low) * u for _, low, high, u, *_ in rows)


def bits(values):
    return tuple(float(x).hex() for x in values)


class GapTests(unittest.TestCase):
    def test_knots_are_measured_from_their_respective_walls(self):
        samples = [(p.y, p.u) for p in POINTS]
        self.assertEqual(step.speed_knots(POINTS), [(1, 0), *samples, (9, 0)])
        shaped = step.speed_knots(POINTS, ledge=(0.25, 0.6), roof=(0.75, 0.2))
        self.assertEqual(shaped[2:-2], samples)
        self.assertEqual((shaped[0], shaped[-1]), ((1, 0), (9, 0)))
        self.assertAlmostEqual(shaped[1][0], 1.025)
        self.assertAlmostEqual(shaped[1][1], 0.45)
        self.assertAlmostEqual(shaped[-2][0], 8.4)
        self.assertAlmostEqual(shaped[-2][1], 0.18)

    def test_default_retains_original_wall_rows_and_dry_layers(self):
        # Outer wet rows of the original unshaped one-cell-per-H inlet.
        wet = step.inlet(REFERENCE, 1, 0.1)
        self.assertEqual(
            bits(wet[0][2:]),
            bits(
                (
                    0.7703571428571427,
                    0.010571428571428574,
                    0.05044285714285714,
                    4.100522614775549,
                )
            ),
        )
        self.assertEqual(
            bits(wet[-1][2:]),
            bits((0.5415189873417718, 0.0, 0.01833987341772151, 2.4725070554480735)),
        )
        for grading in (None, 0, 4):
            raw = slabs(8, grading)
            explicit = slabs(8, grading, ledge=None, roof=None)
            self.assertEqual(list(map(bits, raw)), list(map(bits, explicit)))
            self.assertAlmostEqual(discharge(raw), STRAIGHT, delta=1e-14)
            if grading is not None:
                self.assertTrue(all(row[3:] == (0, 0, 1e-6, 10) for row in raw[:8]))

    def test_independent_triangle_integral_in_every_slab(self):
        for n, grading in ((1, None), (20, None), (20, 0), (5, 3), (28, 8)):
            baseline = slabs(n, grading)
            for lower, upper in (
                ((0.5, 1), None),
                (None, (0.25, 0)),
                (EARLY, LATE),
                ((0.83, 0.21), (0.17, 0.56)),
            ):
                with self.subTest(n=n, grading=grading, ledge=lower, roof=upper):
                    rows = slabs(n, grading, ledge=lower, roof=upper)
                    for before, after in zip(baseline, rows, strict=True):
                        # A U knot cannot affect the grid, V, k or omega.
                        self.assertEqual(
                            bits(before[:3] + before[4:]), bits(after[:3] + after[4:])
                        )
                        _, lo, hi, speed, *_ = after
                        touches_ledge = lower and 1 < hi and lo < 1.1
                        touches_roof = upper and hi > 8.2
                        if not (touches_ledge or touches_roof):
                            self.assertEqual(bits(before), bits(after))
                        change = (
                            area(hi - 1, 0.1, 0.75, lower)
                            - area(lo - 1, 0.1, 0.75, lower)
                            + area(9 - lo, 0.8, 0.9, upper)
                            - area(9 - hi, 0.8, 0.9, upper)
                        )
                        self.assertAlmostEqual(
                            (speed - before[3]) * (hi - lo), change, delta=2e-15
                        )

    def test_equal_discharge_distinct_symmetric_shapes(self):
        # Both choices have f - t = 0.7, hence the same added area.
        target = STRAIGHT + 0.35 * (0.1 * 0.75 + 0.8 * 0.9)
        for n, grading in ((1, None), (28, None), (8, 0), (4, 2), (12, 8)):
            with self.subTest(n=n, grading=grading):
                first = slabs(n, grading, ledge=EARLY, roof=EARLY)
                second = slabs(n, grading, ledge=LATE, roof=LATE)
                for rows in (first, second):
                    self.assertAlmostEqual(discharge(rows), target, delta=1e-14)
                if n == 28 or grading == 8:
                    self.assertGreater(abs(first[-1][3] - second[-1][3]), 1e-5)

    def test_cli_writes_shaped_uniform_and_graded_rows(self):
        for extra, header, expected in (
            (
                [],
                "n,j,u,v_high,k,omega",
                step.inlet(REFERENCE, 4, 0.1, ledge=EARLY, roof=LATE),
            ),
            (
                ["--grading", "3"],
                "j,y_low,y_high,u,v_high,k,omega",
                step.graded_inlet(REFERENCE, 4, 0.1, 3, ledge=EARLY, roof=LATE),
            ),
        ):
            stream = io.StringIO()
            with patch.object(step.backstep_reference, "load", return_value=REFERENCE):
                with redirect_stdout(stream):
                    step.main(
                        [
                            "ref",
                            "4",
                            "0.1",
                            *extra,
                            "--ledge",
                            "0.1",
                            "0.8",
                            "--roof",
                            "0.2",
                            "0.9",
                        ]
                    )
            fields, *rows = csv.reader(io.StringIO(stream.getvalue()))
            self.assertEqual(fields, header.split(","))
            self.assertEqual(list(map(bits, rows)), list(map(bits, expected)))

    def test_signed_moments_and_panel_variance(self):
        # One triangle with a 2 m/s peak at mid-height. An eight-panel
        # grid loses exactly 8 * 0.5²/12 of its integrated squared speed.
        points = (SimpleNamespace(y=5.0, u=2.0, uu=0.02, v=0.0, vv=0.0),)
        ref = SimpleNamespace(profiles={-4: points})
        rows = step.inlet(ref, 1, 0.1)
        panels = [(1.0, r.u, r.k, r.omega) for r in rows]
        report = step.moments(points, panels)
        self.assertAlmostEqual(report["volume_m3_s"], 8)
        self.assertAlmostEqual(report["profile_momentum_x_n"], 32 / 3)
        self.assertAlmostEqual(report["momentum_x_n"], 10.5)
        self.assertAlmostEqual(report["displacement_m"], 0)
        self.assertAlmostEqual(report["momentum_thickness_m"], -2.5)
        self.assertAlmostEqual(report["profile_momentum_thickness_m"], -8 / 3)
        self.assertAlmostEqual(report["turbulent_energy_w"], 0.0075 * 10.5)
        self.assertAlmostEqual(report["profile_ledge_cf"], 1 / 36000)
        self.assertAlmostEqual(report["panel_roof_cf"], 1 / 36000)
        with self.assertRaises(ValueError):
            step.moments(points, panels[1:])
        with self.assertRaises(ValueError):
            step.moments(points, [(1.0, 8.0, 1.0, 1.0)])

    def test_matched_mass_retains_distinct_momentum_and_shear(self):
        def result(knot, graded):
            stream = io.StringIO()
            with patch.object(step.backstep_reference, "load", return_value=REFERENCE):
                with redirect_stdout(stream):
                    step.main(
                        [
                            "ref",
                            "8",
                            "0.1",
                            "--moments",
                            "--roof",
                            *map(str, knot),
                            *graded,
                        ]
                    )
            (row,) = csv.DictReader(io.StringIO(stream.getvalue()))
            return {k: float(v) for k, v in row.items()}

        for options in ([], ["--grading", "5"]):
            a, b = (result(knot, options) for knot in (EARLY, LATE))
            self.assertAlmostEqual(a["volume_m3_s"], b["volume_m3_s"])
            self.assertAlmostEqual(a["displacement_m"], b["displacement_m"])
            self.assertAlmostEqual(
                b["profile_momentum_x_n"] - a["profile_momentum_x_n"],
                0.8 * 0.9**2 * 7 / 300,
            )
            self.assertAlmostEqual(a["profile_roof_cf"] / b["profile_roof_cf"], 8 / 4.5)
            self.assertLess(a["momentum_x_n"], a["profile_momentum_x_n"])

    def test_invalid_knots_fail_on_either_wall_without_partial_output(self):
        for side in ("ledge", "roof"):
            for knot in (
                (0, 0.2),
                (1, 0.8),
                (-0.1, 0),
                (1.1, 1),
                (0.5, -0.01),
                (0.5, 1.01),
                (math.nan, 0.5),
                (0.2, math.inf),
                (0.2, math.nan),
            ):
                with self.subTest(side=side, knot=knot):
                    with self.assertRaises(ValueError):
                        step.speed_knots(POINTS, **{side: knot})
                    with self.assertRaises(ValueError):
                        slabs(4, 3, **{side: knot})
            for values in (["0.3"], ["1", "0.8"], ["0.1", "nan"]):
                stream = io.StringIO()
                with patch.object(
                    step.backstep_reference, "load", return_value=REFERENCE
                ):
                    with redirect_stdout(stream), redirect_stderr(io.StringIO()):
                        with self.assertRaises(SystemExit) as error:
                            step.main(["ref", "4", "0.1", "--" + side, *values])
                self.assertEqual(error.exception.code, 2)
                self.assertEqual(stream.getvalue(), "")


if __name__ == "__main__":
    unittest.main()
