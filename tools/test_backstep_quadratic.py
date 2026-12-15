"""Check QCR2000 directions, error bounds and station holdout independently."""

from contextlib import redirect_stdout
import csv
from dataclasses import replace
from io import StringIO
from itertools import product
import math
import unittest
from unittest.mock import patch

import backstep_anisotropy
import backstep_quadratic as quadratic
from backstep_reference import ProfilePoint


def tensor_direction(ux, uy, vx, vy):
    # Evaluate the full tensor using the two contractions in the TMR formula.
    # Include a nonzero isotropic stress as a check that it cancels.
    g = ((ux, uy, 0), (vx, vy, 0), (0, 0, 0))
    xyz = range(3)
    norm = math.sqrt(sum(z * z for row in g for z in row))
    trace = sum(g[i][i] for i in xyz)
    tau = [
        [g[i][j] + g[j][i] - (2 * trace / 3 + 1) * (i == j) for j in xyz] for i in xyz
    ]
    rotation = [[(g[i][j] - g[j][i]) / (norm or 1) for j in xyz] for i in xyz]

    def corrected(i, j):
        return tau[i][j] - 0.3 * sum(
            rotation[i][k] * tau[j][k] + rotation[j][k] * tau[i][k] for k in xyz
        )

    return (corrected(1, 1) - corrected(0, 0)) / 2, corrected(0, 1)


class DirectionTests(unittest.TestCase):
    def test_tensor_including_rotation_and_dilation(self):
        for gradient in product((-2, 0, 3), repeat=4):
            with self.subTest(gradient=gradient):
                _, axis = quadratic.directions(*gradient)
                n, s = tensor_direction(*gradient)
                self.assertAlmostEqual(axis[0], n)
                self.assertAlmostEqual(axis[1], s)

    def test_reversing_simple_shear_preserves_normal_difference(self):
        for sign in (-1, 1):
            linear, qcr = quadratic.directions(0, 2 * sign, 0, 0)
            self.assertEqual(linear, (0, 2 * sign))
            self.assertEqual(qcr, (1.2, 2 * sign))
        zero = ((0, 0), (0, 0))
        self.assertEqual(quadratic.directions(0, 0, 0, 0), zero)
        self.assertEqual(quadratic.directions(0, 3, -3, 0), zero)

    def test_ray_distance_ignores_scale_and_forbids_negative_viscosity(self):
        for k in (1e-15, 1, 1e15):
            self.assertAlmostEqual(quadratic.lower_bound(3, 4, (3 * k, 4 * k)), 0)
            self.assertAlmostEqual(quadratic.lower_bound(3, 4, (k, 0)), 4)
            self.assertAlmostEqual(quadratic.lower_bound(3, 4, (0, -k)), 5)
            self.assertAlmostEqual(quadratic.lower_bound(3, 4, (-4 * k, 3 * k)), 5)
        self.assertEqual(quadratic.lower_bound(3, 4, (0, 0)), 5)

    def test_invalid_inputs(self):
        with self.assertRaises(ValueError):
            quadratic.directions(0, 0, math.inf, 0)
        with self.assertRaises(ValueError):
            quadratic.lower_bound(1, math.nan, (1, 0))


XS = (1, 1.5, 2, 3, 4)
YS = (0.1, 0.15, 0.2, 0.3, 0.4)


def sample(y, u, v, n, s):
    return ProfilePoint(y, u, v, 0.1 + n, 0.1 - n, -s, 0, 0, 0, 0)


def manufactured():
    return {
        x: tuple(
            sample(
                y,
                x * x + 2 * x * y + 3 * y * y,
                4 * x * x - 5 * x * y + 6 * y * y,
                0.02,
                -0.01,
            )
            for y in YS
        )
        for x in XS
    }


class GradientTests(unittest.TestCase):
    def test_nonuniform_grid_and_every_shared_stencil(self):
        profiles = manufactured()
        profiles[0] = ()  # No upstream sampling across the lip.
        centers = list(quadratic.rows(profiles))
        self.assertEqual(len(centers), 9)
        for row in centers:
            x, y = row["x"], row["y"]
            self.assertAlmostEqual(row["ux"], 2 * x + 2 * y)
            self.assertAlmostEqual(row["uy"], 2 * x + 6 * y)
            self.assertAlmostEqual(row["vx"], 8 * x - 5 * y)
            self.assertAlmostEqual(row["vy"], -5 * x + 12 * y)
            self.assertAlmostEqual(row["normal_pa"], 0.02)
            self.assertAlmostEqual(row["shear_pa"], -0.01)
        all_cases = list(quadratic.rows(profiles, stencils=True))
        previous = backstep_anisotropy.rows(profiles, stencils=True)
        self.assertEqual(len(all_cases), 100)
        for row, check in zip(all_cases, previous, strict=True):
            for key in ("x", "y", "x_stencil", "y_stencil"):
                self.assertEqual(row[key], check[key])
            self.assertAlmostEqual(row["linear_bound_pa"], check["residual_pa"])
            self.assertAlmostEqual(
                row["linear_bound_fraction"], check["residual_fraction"]
            )

    def test_holdout_gradient_and_means_use_only_bracketing_stations(self):
        profiles = manufactured()
        point = next(
            r
            for r in quadratic.rows(profiles, holdout=True)
            if (r["x"], r["y"]) == (2, 0.2)
        )
        # Secant across 1.5 to 3. Interpolating x² at 2 adds 0.5.
        self.assertAlmostEqual(point["ux"], 4.9)
        self.assertAlmostEqual(point["vx"], 17)
        self.assertAlmostEqual(point["uy"], 5.2)
        self.assertAlmostEqual(point["vy"], -7.6)
        self.assertAlmostEqual(point["u_m_s"], profiles[2][2].u + 0.5)
        self.assertAlmostEqual(point["v_m_s"], profiles[2][2].v + 2)
        held = list(quadratic.rows(profiles, holdout=True, stencils=True))
        self.assertEqual(len(held), 80)
        for x in XS[1:-1]:
            changed = {
                **profiles,
                x: tuple(replace(p, u=100 * p.y, v=-300 * p.y) for p in profiles[x]),
            }
            repeated = quadratic.rows(changed, holdout=True, stencils=True)
            self.assertEqual(
                [r for r in held if r["x"] == x], [r for r in repeated if r["x"] == x]
            )

    def test_station_scores_weight_each_knot_once_and_allow_zero_target(self):
        # Simple positive shear. At 1.5 H all target stress is shear,
        # at 2 H it is normal and at 3 H both components vanish.
        profiles = {
            x: tuple(sample(y, y, 0, 0.003 * (x == 2), 0.004 * (x == 1.5)) for y in YS)
            for x in XS
        }
        for holdout in (False, True):
            a, b, c, total = quadratic.stations(profiles, holdout=holdout)
            self.assertEqual((a["x"], b["x"], c["x"], total["x"]), (1.5, 2, 3, "all"))
            self.assertEqual(a["linear_wins_all_stencils"], 3)
            self.assertEqual(b["quadratic_wins_all_stencils"], 3)
            self.assertIsNone(c["linear_bound_fraction"])
            self.assertIsNone(c["quadratic_bound_fraction"])
            self.assertEqual(total["knots"], 9)
            self.assertAlmostEqual(total["linear_bound_fraction"], 0.6)
            expected = math.hypot(0.6 * 4, 3) / (5 * math.hypot(0.6, 1))
            for prefix in ("min_", "", "max_"):
                self.assertAlmostEqual(
                    total[prefix + "quadratic_bound_fraction"], expected
                )

    def test_reject_missing_heights_or_insufficient_stations(self):
        with self.assertRaises(ValueError):
            list(quadratic.rows({1: (), 2: ()}))
        with self.assertRaises(ValueError):
            list(quadratic.rows({**manufactured(), 2: ()}, holdout=True))

    def test_cli_does_not_publish_inferred_viscosities(self):
        for options, count in [
            ([], 9),
            (["--stencils"], 100),
            (["--holdout", "--stations"], 4),
        ]:
            out = StringIO()
            with (
                patch("backstep_growth.load", return_value=manufactured()),
                patch("sys.argv", ["quadratic", "reference", *options]),
                redirect_stdout(out),
            ):
                quadratic.main()
            rows = list(csv.DictReader(StringIO(out.getvalue())))
            self.assertEqual(len(rows), count)
            self.assertEqual(rows[0]["holdout"], str("--holdout" in options))
            self.assertIn("quadratic_bound_fraction", rows[0])
            self.assertFalse(any("nu_m2_s" in key for key in rows[0]))


if __name__ == "__main__":
    unittest.main()
