"""Independent incidence, integral and budget checks for the cut channel."""

import unittest

import numpy as np

import wet_mass_channel as study


def dense_projection(vx, vy, w, method):
    """Assemble both incidence maps face-by-face, without using row symmetry."""
    n = len(vx)
    h = 1 / n
    mass = []
    divergence = np.zeros((n * n, vx.size + vy.size))
    gradient = np.zeros_like(divergence)

    def face(left, right, volume, area, force):
        col = len(mass)
        mass.append(study.RHO * volume)
        divergence[left, col], divergence[right, col] = area, -area
        gradient[left, col], gradient[right, col] = -force, force

    for j in range(n):
        opening = w * h if j in (0, n - 1) else h
        for i in range(n):
            face(j * n + (i - 1) % n, j * n + i, h * opening, opening, opening)
    for j in range(1, n):
        span = h
        if j in (1, n - 1):
            span *= 0.5 + (w / 2 if method in ("mac", "aperture") else w)
        for i in range(n):
            face(
                (j - 1) * n + i,
                j * n + i,
                h * span,
                span if method == "mass_flux" else h,
                h if method in ("aperture", "wall") else span,
            )
    acceleration = gradient.T / np.asarray(mass)[:, None]
    initial = np.concatenate((vx.ravel(), vy.ravel()))
    p = np.linalg.lstsq(
        divergence @ acceleration, divergence @ initial / study.DT, rcond=None
    )[0]
    return initial - study.DT * acceleration @ p, p.reshape(vx.shape)


class ChannelTest(unittest.TestCase):
    def test_periodic_and_mean_modes_against_dense_system(self):
        generator = np.random.default_rng(317)
        for n in (5, 8):
            vx = generator.normal(size=(n, n))
            vy = generator.normal(size=(n - 1, n))
            for method in study.METHODS:
                with self.subTest(n=n, method=method):
                    grid = study.channel(n, 0.3, method)
                    x, y, p = study.project(grid, vx, vy)
                    speed, pressure = dense_projection(vx, vy, 0.3, method)
                    np.testing.assert_allclose(
                        np.concatenate((x.ravel(), y.ravel())),
                        speed,
                        rtol=0,
                        atol=2e-13,
                    )
                    np.testing.assert_allclose(
                        p - p.mean(), pressure, rtol=0, atol=2e-12
                    )
                    self.assertAlmostEqual(np.sum(p * grid.height), 0, places=11)

    def test_integrated_flow_and_forcing_against_quadrature(self):
        nodes, weights = np.polynomial.legendre.leggauss(12)
        n = 8
        k = 2 * np.pi
        x = np.arange(n) / n
        xq = x[None, :] + (nodes[:, None] + 1) / (2 * n)
        for method in study.METHODS:
            grid = study.channel(n, 0.25, method)
            ux, uy, mean = study.flow(grid)
            _, _, ax, ay = study.load(grid)
            lower = grid.edges[0, 0]
            length = 1 - 2 * lower

            def level(y):
                return np.pi * (y - lower) / length

            def y_average(edges, field):
                points = edges[:-1] + np.diff(edges, axis=0) * (nodes + 1) / 2
                return (field(points) @ weights[:, None]) / 2

            x_cos = weights @ np.cos(k * xq) / 2
            expected_x = y_average(grid.edges, lambda y: np.sin(2 * level(y))) * np.sin(
                k * x
            )
            expected_y = -2 * length * np.sin(level(grid.edges[1:-1])) ** 2 * x_cos
            expected_mean = (
                -2
                * length
                * y_average(grid.dual_edges, lambda y: np.sin(level(y)) ** 2)
                * x_cos
            )
            expected_ax = (
                -0.4
                * k
                / study.RHO
                * np.sin(k * x + 0.43)
                * y_average(
                    grid.edges, lambda y: 1 + 0.9 * (y - 0.5) + 0.75 * (y - 0.5) ** 2
                )
            )
            expected_ay = (
                study.G
                + 0.4
                / study.RHO
                * (0.9 + 1.5 * (grid.edges[1:-1] - 0.5))
                * (weights @ np.cos(k * xq + 0.43))
                / 2
            )
            for actual, expected in (
                (ux, expected_x),
                (uy, expected_y),
                (mean, expected_mean),
                (ax, expected_ax),
                (ay, expected_ay),
            ):
                np.testing.assert_allclose(actual, expected, rtol=0, atol=4e-15)
            stored = uy * grid.h / grid.flux_area
            net = study.divergence_flux(grid, ux, stored)
            np.testing.assert_allclose(net, 0, rtol=0, atol=2e-16)

    def test_missing_mass_body_impulse_and_exact_head(self):
        rho, g, dt = study.RHO, study.G, study.DT
        n = 32
        for w in study.FRACTIONS:
            for method in study.METHODS:
                with self.subTest(method=method, w=w):
                    row = study.measure(n, w, method)
                    lost = rho * w / n if method in ("mac", "aperture") else 0
                    mass = rho * (1 - 2 * (1 - w) / n)
                    self.assertAlmostEqual(row["mass_y_error_kg"], -lost)
                    self.assertAlmostEqual(row["mass_x_error_kg"], 0)
                    self.assertAlmostEqual(row["body_y_ns"], dt * g * (mass - lost))
                    self.assertAlmostEqual(row["pressure_y_error_ns"], dt * g * lost)
                    self.assertAlmostEqual(row["impulse_residual_y_ns"], 0, places=14)
                    self.assertLess(row["rest_max_m_s"], 1e-13)
                    imposed = (1 - w) / (1 + w) if method == "aperture" else 0
                    mismatch = abs(w - 0.5) if method == "mass_flux" else 0
                    self.assertAlmostEqual(
                        row["imposed_head_max_m_s"], dt * g * imposed
                    )
                    self.assertAlmostEqual(
                        row["body_physical_max_m_s"], dt * g * mismatch
                    )
                    sample = 1 - w if method == "aperture" else 0
                    centroid = {"wall": w, "aperture": 0}.get(method, 1 - w)
                    self.assertAlmostEqual(
                        row["rest_sample_max_pa"], rho * g * sample / (2 * n)
                    )
                    self.assertAlmostEqual(
                        row["rest_centroid_max_pa"], rho * g * centroid / (2 * n)
                    )

    def test_pressure_power_and_physical_speed_are_distinguishable(self):
        for method in study.METHODS:
            row = study.measure(32, 0.875, method)
            if method == "mac":
                self.assertLess(row["pressure_work_j"], 0)
                self.assertGreater(
                    row["abs_work_defect_j"], abs(row["pressure_work_j"])
                )
            else:
                self.assertEqual(row["abs_work_defect_j"], 0)
                self.assertAlmostEqual(row["pressure_work_j"], 0, places=14)
            if method == "mass_flux":
                self.assertGreater(row["stored_max_m_s"], row["physical_max_m_s"])
                self.assertGreater(row["stored_rms_m_s"], row["physical_rms_m_s"])
            else:
                self.assertEqual(row["stored_max_m_s"], row["physical_max_m_s"])
                self.assertEqual(row["stored_rms_m_s"], row["physical_rms_m_s"])

    def test_density_increases_at_fixed_cut_fraction(self):
        for method in study.METHODS:
            for w in study.FRACTIONS:
                previous = None
                for n in study.DENSITIES:
                    with self.subTest(method=method, w=w, n=n):
                        row = study.measure(n, w, method)
                        self.assertLess(row["divergence_max_s_inv"], 1e-10)
                        if previous is not None:
                            for key in (
                                "physical_max_m_s",
                                "physical_rms_m_s",
                                "stored_max_m_s",
                                "stored_rms_m_s",
                                "sample_max_pa",
                                "sample_rms_pa",
                                "centroid_max_pa",
                                "centroid_rms_pa",
                            ):
                                self.assertLess(row[key], previous[key], key)
                        previous = row

    def test_rejects_unknown_and_degenerate_geometry(self):
        for n, w, method in (
            (3, 0.5, "wall"),
            (16, 0, "wall"),
            (16, 1.1, "mac"),
            (16, float("nan"), "mac"),
            (16, 1, "other"),
        ):
            with self.assertRaises(ValueError):
                study.measure(n, w, method)


if __name__ == "__main__":
    unittest.main()
