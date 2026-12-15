"""Analytic moments, face tractions and unsteady checks on an inclined prism."""

import math
import unittest

try:
    import numpy as np

    from diamond_fem import Model
    from prism_reference import Integrator
except ModuleNotFoundError as error:
    if error.name not in ("numpy", "scipy"):
        raise
    Model = None


RADIUS = 0.25 / math.sqrt(2)


def moment(i, j, center):
    """Wet integral of X^i Y^j, X=x−center, Y=1/2−y.

    Subtract the triangular hole |X|+Y ≤ R from the complete duct.
    """
    full = (
        ((2 - center) ** (i + 1) - (-center) ** (i + 1))
        / (i + 1)
        * 0.5 ** (j + 1)
        / (j + 1)
    )
    if i % 2:
        return full
    solid = (
        2
        * RADIUS ** (i + j + 2)
        * math.factorial(i)
        * math.factorial(j)
        / math.factorial(i + j + 2)
    )
    return full - solid


@unittest.skipIf(Model is None, "requires NumPy and SciPy")
class DiamondTests(unittest.TestCase):
    def test_shifted_duct_area_and_constraints_follow_both_slopes(self):
        for shift, grade in ((-0.375, 1), (0.017, 2.5), (0.375, 4)):
            f = Model(3, grade, shift_x=shift)
            x, y = f.velocity_xy.T
            m = len(x)
            self.assertEqual(m, 55 * 13)
            self.assertEqual(len(f.pressure_xy), 28 * 7)
            self.assertAlmostEqual(f.mass.sum(), 1 - 0.25**2 / 2, places=14)
            self.assertAlmostEqual(
                (f.mass @ (x - 0.75 - shift)).sum(),
                moment(1, 0, 0.75 + shift),
                places=14,
            )
            distance = abs(x - 0.75 - shift) + (0.5 - y) - RADIUS
            self.assertGreaterEqual(min(distance), -1e-15)
            wall = abs(distance) < 1e-15
            np.testing.assert_array_equal(f.solid, np.flatnonzero(wall))
            np.testing.assert_array_equal(f.inlet, np.flatnonzero(x == 0))
            self.assertEqual(len(np.unique(f.constrained)), len(f.constrained))
            np.testing.assert_array_equal(
                np.isin(np.arange(2 * m), f.constrained),
                np.r_[wall | (x == 0), wall | (y == 0) | (y == 0.5)],
            )

    def test_physical_polynomials_integrate_through_the_variable_jacobian(self):
        center = 0.671
        f = Model(3, shift_x=center - 0.75, mu=0.7)
        x = f.velocity_xy[:, 0] - center
        y = 0.5 - f.velocity_xy[:, 1]
        u, v = x * y + x**2, y**2 + x**2
        vel = np.r_[u, v]
        test = 0.5 - f.pressure_xy[:, 1]

        def integ(i, j):
            return moment(i, j, center)

        self.assertAlmostEqual(
            u @ (f.mass @ u), integ(2, 2) + 2 * integ(3, 1) + integ(4, 0), places=13
        )
        self.assertAlmostEqual(
            test @ (f.divergence @ vel), 2 * integ(1, 1) - integ(0, 2), places=13
        )
        # In physical coordinates, u_x=Y+2X, v_y=−2Y and u_y+v_x=X.
        strain = 10 * integ(0, 2) + 8 * integ(1, 1) + 9 * integ(2, 0)
        self.assertAlmostEqual(vel @ (f.stiffness @ vel), 0.7 * strain, delta=1e-11)
        cx, cy = np.split(f.convection(vel), 2)
        self.assertAlmostEqual(x**2 @ cx, 3 * integ(4, 1) + integ(5, 0), places=13)
        self.assertAlmostEqual(x**2 @ cy, 2 * integ(5, 0) - 2 * integ(2, 3), places=13)

    def test_partial_bins_use_wet_gradient_full_symmetric_stress_and_pressure_datum(
        self,
    ):
        shift = -0.029
        center = 0.75 + shift
        mu = 0.3
        f = Model(4, 2.5, shift_x=shift, mu=mu)
        x = f.velocity_xy[:, 0] - center
        y = 0.5 - f.velocity_xy[:, 1]
        vel = np.r_[x * y + x**2, y**2 + x**2]
        px, py = f.pressure_xy.T
        p = 1.6 - px + 0.3 * py
        for count in (1, 4, 7, 19):
            loads = f.wall_bins(vel, p, count)
            self.assertEqual(loads.shape, (2, count, 2))
            # Pressure and stress here are affine on each face. Evaluate
            # at the bin midpoint independently of the fitted subdivisions.
            width = RADIUS / count
            for face, s in enumerate((-1, 1)):
                mid = (np.arange(count) + 0.5) * width + (face - 1) * RADIUS
                depth = RADIUS - abs(mid)
                pressure = 1.6 - center - mid + 0.3 * (0.5 - depth)
                viscous = mu * (2 * s * (depth + 2 * mid) - mid)
                expected = np.column_stack((-s * pressure, viscous)) * width
                np.testing.assert_allclose(loads[face], expected, rtol=0, atol=1e-13)
            np.testing.assert_allclose(
                loads.sum(axis=(0, 1)), f.surface(vel, p), atol=1e-13
            )

    def test_weak_drag_on_constrained_rows_recovers_prescribed_total_force(self):
        mu = 0.23
        f = Model(3, mu=mu)
        x = f.velocity_xy[:, 0] - 0.75
        y = 0.5 - f.velocity_xy[:, 1]
        vel = np.r_[x * y + x**2, y**2 + 0.5 * x**2]
        p = 2 - f.pressure_xy[:, 0]
        # This field has zero mixed strain, including on the adjoining
        # symmetry plane. The X forcing −div(stress)_x is −1−4μ.
        force = (-1 - 4 * mu) * (f.mass @ np.ones(len(x)))
        internal = f.stiffness @ vel - f.divergence.T @ p
        weak = (force - internal[: len(x)])[f.solid].sum()
        expected = (1 + 4 * mu) * RADIUS**2
        self.assertAlmostEqual(weak, expected, places=12)
        self.assertAlmostEqual(sum(f.surface(vel, p)), expected, places=12)

    def test_tangential_reservoir_flux_is_removed_with_consistent_mass(self):
        f = Model(4)
        x, y = f.velocity_xy.T
        vel = np.r_[np.full_like(x, 0.25), y**2]
        delta = f.reservoir_convection(vel) - f.convection(vel)
        self.assertAlmostEqual(delta @ vel, 0.25 * 0.5**5 / 5, places=14)
        np.testing.assert_array_equal(delta[: len(x)], 0)
        np.testing.assert_array_equal(delta[len(x) :][x > 0], 0)
        vel[f.inlet[1]] = 0
        with self.assertRaisesRegex(ValueError, "uniform X velocity"):
            f.reservoir_convection(vel)

    def test_empty_duct_acceleration_and_hold_have_exact_pressure_and_flux(self):
        f = Model(3, obstacle=False)
        flow = Integrator(f, 16)
        old = current = np.zeros(flow.size)
        m = len(f.velocity_xy)
        for step in range(1, 17):
            t = min(1, step / 8)
            end = 0.25 * t**2 * (3 - 2 * t)
            nxt, p, adv = flow.advance(current, old, end)
            np.testing.assert_allclose(nxt[:m], end, rtol=0, atol=1e-11)
            np.testing.assert_allclose(nxt[m:], 0, atol=1e-11)
            expected = (2 - f.pressure_xy[:, 0]) * (end - current[0]) / flow.dt
            np.testing.assert_allclose(p, expected, rtol=0, atol=3e-9)
            self.assertAlmostEqual(f.outlet_flux(nxt), 0.5 * end, places=12)
            np.testing.assert_array_equal(f.wall_bins(nxt, p), 0)
            record = flow.interval(step, current, nxt, p, adv)
            self.assertEqual(record["weak_drag_n"], 0)
            old, current = current, nxt

    def test_unsteady_surface_and_weak_drag_approach_each_other_in_both_windows(self):
        def discrepancy(n):
            rows = list(Integrator(Model(n), 32).history())
            loads = (
                np.array(
                    [
                        [r[k] for k in ("pressure_n", "shear_n", "weak_drag_n")]
                        for r in rows
                    ]
                )
                .reshape(2, 16, 3)
                .mean(axis=1)
            )
            self.assertTrue(np.all(loads > 0))
            return abs(loads[:, 0] + loads[:, 1] - loads[:, 2])

        small, medium, large = (discrepancy(n) for n in (2, 4, 8))
        self.assertTrue(np.all(large < medium))
        self.assertTrue(np.all(medium < small))

    def test_invalid_geometry_material_and_bin_count_are_rejected(self):
        with self.assertRaisesRegex(ValueError, "divisions"):
            Model(1)
        with self.assertRaisesRegex(ValueError, "grading"):
            Model(4, math.nan)
        with self.assertRaisesRegex(ValueError, "shift_x"):
            Model(4, shift_x=1)
        with self.assertRaisesRegex(ValueError, "viscosity"):
            Model(4, mu=-0.5)
        with self.assertRaisesRegex(ValueError, "bin count"):
            Model(4).wall_bins(None, None, 0)


if __name__ == "__main__":
    unittest.main()
