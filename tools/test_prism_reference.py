"""Checks on the independent transient pressure and drag reference."""

import unittest

try:
    import numpy as np
    from prism_fem import Model
    from prism_reference import Integrator, mesh, reference, speed
except ModuleNotFoundError as error:
    if error.name not in ("numpy", "scipy"):
        raise
    Model = None


@unittest.skipIf(Model is None, "requires NumPy and SciPy")
class PrismReferenceTests(unittest.TestCase):
    def test_fitted_intervals_leave_the_exact_fluid_area(self):
        for offset in (-0.375, -0.071, 0, 0.375):
            for exponent in (1, 2.5, 4):
                x, y = mesh(3, exponent, offset)
                self.assertIn(0.625 + offset, x)
                self.assertIn(0.875 + offset, x)
                self.assertIn(0.375, y)
                model = Model(x, y, shift_x=offset)
                self.assertAlmostEqual(2 * model.mass.sum(), 2 - 0.25**2, places=12)

    def test_reject_unsupported_mesh_and_clock(self):
        for case in (
            (1, 8),
            (33, 8),
            (4, 7),
            (4, 0),
            (3, 8, float("nan")),
            (2, 8, 0.5),
            (2, 8, 5),
            (2, 8, 3, 0.5),
        ):
            with self.assertRaises(ValueError):
                reference(*case)

    def test_empty_duct_exact_unsteady_plug_pressure_and_hold(self):
        # Uniform velocity U(t), p(x) = (2-x) dU/dt. No convective,
        # viscous or transverse terms occur at any stage of the ramp.
        model = Model(*mesh(3, 2.25, 0), obstacle=False)
        flow = Integrator(model, 16)
        older = current = np.zeros(flow.size)
        m = len(model.velocity_xy)
        for step in range(1, 17):
            end = (
                0.25
                if step >= 8
                else 0.25 * (3 * (step / 8) ** 2 - 2 * (step / 8) ** 3)
            )
            nxt, p, adv = flow.advance(current, older, end)
            np.testing.assert_allclose(nxt[:m], end, rtol=0, atol=1e-11)
            np.testing.assert_allclose(nxt[m:], 0, rtol=0, atol=1e-11)
            np.testing.assert_allclose(adv, 0, rtol=0, atol=1e-12)
            exact = (2 - model.pressure_xy[:, 0]) * (end - current[0]) / flow.dt
            np.testing.assert_allclose(p, exact, rtol=0, atol=2e-9)
            record = flow.interval(step, current, nxt, p, adv)
            self.assertEqual(record["weak_drag_n"], 0)
            self.assertEqual(record["pressure_n"], 0)
            self.assertEqual(record["shear_n"], 0)
            older, current = current, nxt

    def test_momentum_reaction_is_invariant_to_test_extension(self):
        model = Model(*mesh(3, 2.5, 0))
        flow = Integrator(model, 16)
        zero = np.zeros(flow.size)
        v, p, c = flow.advance(zero, zero, speed(1 / 16))
        row = flow.interval(1, zero, v, p, c)
        # Extend unit X from all solid nodes to a strip around the
        # prism, vanishing on the entire exterior except symmetry.
        x, y = model.velocity_xy.T
        extension = np.minimum(
            np.clip((x - 0.1) / 0.4, 0, 1), np.clip((1.75 - x) / 0.5, 0, 1)
        )
        extension *= np.clip(y / 0.3, 0, 1)
        np.testing.assert_array_equal(extension[model.solid], 1)
        test = np.r_[extension, np.zeros_like(x)]
        weak = 2 * (
            (model.divergence @ test) @ p
            - (model.stiffness @ test) @ (v / 2)
            - extension @ model.mass @ (v[: len(x)] / flow.dt)
        )
        self.assertAlmostEqual(weak, row["weak_drag_n"], places=11)
        self.assertGreater(weak, 0.0)

    def test_zero_incoming_tangential_momentum_uses_consistent_edge_mass(self):
        model = Model(*mesh(3, 2.5, 0))
        x, y = model.velocity_xy.T
        v = np.r_[np.full_like(x, 0.25), y**2]
        extra = model.reservoir_convection(v) - model.convection(v)
        # Testing against y² gives U times the integral of y⁴ on the inlet.
        self.assertAlmostEqual(extra @ v, 0.25 * 0.5**5 / 5, places=14)
        np.testing.assert_array_equal(extra[: len(x)], 0)
        np.testing.assert_array_equal(extra[len(x) :][x > 0], 0)
        v[model.inlet[0]] *= 2
        with self.assertRaises(ValueError):
            model.reservoir_convection(v)

    def test_flux_and_residual_checks_reject_damaged_endpoints(self):
        model = Model(*mesh(3, 2, 0))
        flow = Integrator(model, 16)
        zero = np.zeros(flow.size)
        v, p, c = flow.advance(zero, zero, speed(1 / 16))
        for bad in (v * 1.01, np.zeros_like(v)):
            with self.assertRaises(ArithmeticError):
                flow.interval(1, zero, bad, p, c)
        with self.assertRaises(ArithmeticError):
            flow.interval(1, zero, v, p + 1, c)

    def test_independent_refinement_of_stress_and_time(self):
        def means(n, k):
            rows = reference(n, k)
            self.assertAlmostEqual(sum(r["inlet_m3"] for r in rows), 3 / 128, places=13)
            return np.array(
                [
                    [
                        np.mean([r[f] for r in group])
                        for f in ("weak_drag_n", "pressure_n", "shear_n")
                    ]
                    for group in (rows[: k // 2], rows[k // 2 :])
                ]
            )

        x4, x8 = means(4, 64), means(8, 64)

        # Weak drag should lie closer to the surface integral as the
        # corner gradients are resolved. The two are independent outputs.
        def discrepancy(v):
            return abs(v[:, 0] - v[:, 1] - v[:, 2])

        self.assertTrue(np.all(discrepancy(x8) < discrepancy(x4)))
        self.assertTrue(np.all(x8 > 0))
        x16, x32 = means(8, 16), means(8, 32)
        self.assertTrue(
            np.all(abs(x8[:, 0] - x32[:, 0]) < 0.4 * abs(x32[:, 0] - x16[:, 0]))
        )


if __name__ == "__main__":
    unittest.main()
