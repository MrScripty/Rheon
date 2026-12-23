"""Check corrected wall masses, physical flux and work independently."""

import unittest

import numpy as np

import wall_flux_moments as study
import wet_mass_channel as channel


def dense_projection(model, vx, vy):
    """Form the complete physical incidence and solve in stored velocities."""
    n = len(vx)
    area = model.grid.h
    div = np.zeros((n * n, vx.size + vy.size))
    for j, height in enumerate(model.grid.height[:, 0]):
        for i in range(n):
            cell = j * n + i
            div[cell, cell] = -height
            div[cell, j * n + (i + 1) % n] = height
            if j:
                div[cell, vx.size + i :: n] -= area * model.transform[j - 1]
            if j + 1 < n:
                div[cell, vx.size + i :: n] += area * model.transform[j]
    mass = np.repeat(np.r_[model.grid.mass_x[:, 0], model.mass_y[:, 0]], n)
    inverse_force = div.T / mass[:, None]
    graph = div @ inverse_force
    initial = np.r_[vx.ravel(), vy.ravel()]
    p = np.linalg.lstsq(graph, -div @ initial / channel.DT, rcond=None)[0]
    spectrum = np.linalg.eigvalsh(graph)
    return (
        initial + channel.DT * inverse_force @ p,
        p.reshape(n, n),
        spectrum[-1] / spectrum[1],
    )


class WallFluxMomentTests(unittest.TestCase):
    def test_minimum_norm_and_positive_mass_at_wet_widths(self):
        for count in (4, 6):
            for w in np.linspace(0.001, 1.0, 33):
                x = w + np.arange(count)
                c = study.weights(w, count)
                g = study.force_weights(w, count)
                self.assertAlmostEqual(c.sum(), 1.0, delta=2e-14)
                self.assertAlmostEqual(c @ x, 0.0, delta=2e-14)
                self.assertAlmostEqual(c @ (x * x), 0.0, delta=7e-14)
                self.assertAlmostEqual(g.sum(), w - 0.5, delta=1e-15)
                self.assertAlmostEqual(g @ (x - w), -0.5 * w * w, delta=2e-15)
                # Difference stencils span the null spaces of the moment
                # constraints. The minimum-norm answers are orthogonal.
                np.testing.assert_allclose(np.diff(c, n=3), 0.0, atol=2e-14)
                np.testing.assert_allclose(np.diff(g, n=2), 0.0, atol=1e-15)
                self.assertGreater(min(1 + (w - 0.5) * c), 0)

    def test_quadratic_reaction_across_unequal_ends(self):
        # The common h²/8 endpoint offset cancels over a complete column.
        n = 17
        h = 1 / n
        centers = (np.arange(n) + 0.5) * h
        for count in (4, 6):
            for left, right in ((0.5, 1.0), (0.125, 0.75), (1.0, 0.25)):
                transform = np.eye(n - 1)
                transform[:count, :count] = study.end_block(left, count, "force")[0]
                transform[-count:, -count:] = study.end_block(right, count, "force")[0][
                    ::-1, ::-1
                ]
                a, b = h * (1 - left), 1 - h * (1 - right)
                for degree in (1, 2):
                    applied = (transform.T @ np.diff(centers**degree)).sum()
                    self.assertAlmostEqual(applied, b**degree - a**degree, delta=2e-15)
        self.assertGreater(np.linalg.norm(study.force_weights(0.5, 4)), 0.0)

    def test_body_response_and_interpolation_on_every_rule(self):
        for method, (count, rule) in study.MOMENTS.items():
            for w in channel.FRACTIONS:
                with self.subTest(method=method, w=w):
                    t, mass = study.end_block(w, count, rule)
                    x = np.arange(count) + w
                    self.assertGreater(np.linalg.svd(t, compute_uv=False)[-1], 0.1)
                    np.testing.assert_allclose(t.sum(axis=0), mass, atol=1e-14, rtol=0)
                    np.testing.assert_allclose(t @ (x * x), x * x, atol=5e-14, rtol=0)

                    # A cubic no-slip profile is the first term that can
                    # change. Halving h reduces its defect eightfold.
                    def error(h):
                        speed = (x * h) ** 2 * (1 - x * h)
                        return t @ speed - speed

                    np.testing.assert_allclose(
                        error(0.05), error(0.1) / 8, atol=1e-15, rtol=0
                    )
                    defect = t.sum(axis=1) - 1
                    self.assertAlmostEqual(defect.sum(), w - 0.5, delta=1e-14)
                    if rule == "spread":
                        self.assertAlmostEqual(abs(defect).max(), abs(w - 0.5) / count)

    def test_all_modes_and_condition_against_full_2d_projection(self):
        generator = np.random.default_rng(629)
        for n, w, method in (
            (9, 0.25, "spread4"),
            (11, 1.0, "sym4"),
            (13, 0.5, "force6"),
        ):
            with self.subTest(method=method):
                model = study.column(n, w, method)
                vx = generator.normal(size=(n, n))
                vy = generator.normal(size=(n - 1, n))
                x, y, p = model.project(vx, vy)
                velocity, pressure, condition = dense_projection(model, vx, vy)
                np.testing.assert_allclose(
                    np.r_[x.ravel(), y.ravel()], velocity, atol=7e-14, rtol=0
                )
                np.testing.assert_allclose(p - p.mean(), pressure, atol=3e-12, rtol=0)
                self.assertAlmostEqual(
                    model.pressure_condition() / condition, 1.0, delta=3e-13
                )

    def test_pressure_pairing_for_arbitrary_nonzero_work(self):
        rng = np.random.default_rng(1842)
        for method in study.MOMENTS:
            model = study.column(16, 0.875, method)
            vx = rng.normal(size=(16, 16))
            vy = rng.normal(size=(15, 16))
            p = rng.normal(size=(16, 16))
            fx, fy = model.forces(p)
            power = np.sum(vx * fx) + np.sum(vy * fy)
            self.assertGreater(abs(power), 1e-5)
            self.assertAlmostEqual(
                power, np.sum(p * model.divergence(vx, vy)), delta=2e-15
            )

    def test_controls_against_channel_elimination(self):
        for method in channel.METHODS:
            for w in (0.125, 0.875, 1.0):
                with self.subTest(method=method, w=w):
                    expected = channel.measure(16, w, method)
                    actual = study.measure(16, w, method)
                    for key in expected.keys() & actual.keys() - {"method"}:
                        self.assertAlmostEqual(
                            actual[key], expected[key], delta=2e-13, msg=key
                        )

    def test_hydrostatic_balance_mass_work_and_projection(self):
        for method in study.MOMENTS:
            for w in channel.FRACTIONS:
                with self.subTest(method=method, w=w):
                    row = study.measure(16, w, method)
                    for key in (
                        "mass_x_error_kg",
                        "mass_y_error_kg",
                        "pressure_y_error_ns",
                        "impulse_residual_y_ns",
                        "pressure_work_j",
                        "abs_work_defect_j",
                        "projection_energy_residual_j",
                        "imposed_head_max_m_s",
                        "rest_max_m_s",
                        "rest_sample_max_pa",
                        "divergence_max_s_inv",
                    ):
                        self.assertLess(abs(row[key]), 2e-13, key)
                    if w != 0.5:
                        self.assertGreater(row["body_physical_max_m_s2"], 0.001)
        self.assertAlmostEqual(
            study.measure(16, 1, "sym4")["body_physical_max_m_s2"], 1.125 * channel.G
        )

    def test_invalid_or_overlapping_stencils(self):
        for args in (
            (12, 0.5, "force6"),
            (16, 0, "sym4"),
            (16, 1.2, "edge6"),
            (16, 0.5, "other"),
        ):
            with self.assertRaises(ValueError):
                study.column(*args)


if __name__ == "__main__":
    unittest.main()
