"""Check mixed ray columns independently against the exact solid integrals."""

import unittest

import numpy as np

import bracket_flux_moments as flux
import bracket_mass_loops as solid


class BracketFluxTests(unittest.TestCase):
    def test_reconstructed_apertures_match_each_plane_and_wet_moment(self):
        n = 32
        for d in range(3):
            for shift in flux.SHIFTS:
                face = np.moveaxis(solid.bracket(n, shift, d), d, 0)
                expected = face.sum(axis=(1, 2))
                observed = np.zeros(n - 1)
                for k, rays in flux.columns(n, shift, d):
                    area, mass, operator = flux.construct(n, rays, 6, "force")
                    observed += k * area
                    # Compare independent trapezoids on both cube ends
                    # and the exact integral on the complement of solid.
                    xyz = np.arange(n + 1) / n
                    p = xyz * xyz / 2
                    jumps = np.diff(((xyz[:-1] + xyz[1:]) / 2) ** 2 / 2)
                    force = (operator.T @ jumps).sum() + 0.5 / n
                    moment = p[-1] - sum(
                        (b * b - a * a) * f / (2 * (100 * n) ** 2) for a, b, f in rays
                    )
                    self.assertAlmostEqual(force, moment, places=13)
                    self.assertAlmostEqual(
                        (mass.sum() + 1) / n,
                        1 - sum((b - a) * f / (100 * n) for a, b, f in rays),
                    )
                np.testing.assert_allclose(observed, expected, rtol=1e-13)

    def test_half_wet_end_needs_force_correction_even_without_mass_change(self):
        rays = [(750, 2000, 1.0)]
        _, mass, f = flux.construct(32, rays, 4, "force")
        _, control, g = flux.construct(32, rays, 4, "spread")
        np.testing.assert_allclose(mass, control)
        self.assertGreater(np.linalg.norm(f[:7] - g[:7]), 0.01)
        # A velocity quadratic in wall distance extrapolates to zero.
        u = (np.arange(1, 32) - 7.5) ** 2
        np.testing.assert_allclose((f @ u)[:7], u[:7], rtol=1e-13)

    def test_mass_positive_work_and_active_apertures(self):
        for method in ("edge", "pair", "sym", "spread", "force"):
            for depth in (4, 6):
                r = flux.measure(64, 0.0, 2, depth, method)
                self.assertGreater(r["min_mass_ratio"], 0.0)
                self.assertGreater(r["min_pressure_ratio"], 0.0)
                self.assertLess(r["hydrostatic_max_m_s2"], 2e-13)
                self.assertLess(r["absolute_power_error_w"], 1e-13)
        force = flux.measure(64, 0.0, 0, 6, "force")
        spread = flux.measure(64, 0.0, 0, 6, "spread")
        self.assertLess(abs(force["quadratic_force_error_n"]), 1e-14)
        self.assertGreater(abs(spread["quadratic_force_error_n"]), 1e-6)
        self.assertGreater(
            force["uniform_aperture_error_m_s2"], spread["uniform_aperture_error_m_s2"]
        )

    def test_rejects_short_stencil_and_unsupported_domain(self):
        with self.assertRaises(ValueError):
            flux.construct(16, [(350, 970, 1.0)], 4, "spread")
        with self.assertRaises(ValueError):
            flux.measure(16, 0.0, 0, 6, "force")
