"""Check Fourier pressure blocks against finite differences on complete periodic Y rows."""

import unittest

import numpy as np

import slab_pressure_modes as slab


def physical_rows(n, ky, method):
    """Excite each strip unknown in turn and retain every physical Y neighbour."""
    h = 1 / n
    coarse = n // 8
    # Number of cells across a 2h strip. The left edge is split
    # whenever a fine cell abuts it, including at the fine slab exit.
    cells = [1] * coarse + [2] * (n // 2) + [1] * coarse
    edges = [max(cells[i - 1], count) for i, count in enumerate(cells)]
    phase = np.exp(2j * np.pi * ky * np.arange(n // 2) / (n // 2))

    def expand(pattern, coefficients):
        rows = np.split(coefficients, np.cumsum(pattern)[:-1])
        return [np.vstack([factor * row for factor in phase]) for row in rows]

    pressures = expand(cells, np.eye(sum(cells)))
    velocities = np.eye(sum(edges) + sum(cells))
    ux = expand(edges, velocities[: sum(edges)])
    uy = expand(cells, velocities[sum(edges) :])

    def next_y(row):
        return np.roll(row, -1, axis=0)

    def previous_y(row):
        return np.roll(row, 1, axis=0)

    def flux(row, ny):
        # Integrated normal flow in each cell, summing both fine
        # contributions when viewed from the coarse side.
        return row.reshape(ny, len(row) // ny, -1).sum(axis=1) / len(row)

    divergence = []
    gy = []
    for i, p in enumerate(pressures):
        ny = len(p)
        right = (i + 1) % len(cells)
        normal = flux(ux[right], ny) - flux(ux[i], ny)
        tangent = (uy[i] - previous_y(uy[i])) / ny
        divergence.append((normal + tangent)[: cells[i]])
        gy.append((next_y(p) - p) * ny)

    gx = []
    for i, right in enumerate(pressures):
        left = pressures[i - 1]
        if len(left) == len(right):
            gradient = (right - left) * len(left)
        else:
            exterior, fine, sign = (
                (i - 1, right, -1) if len(left) < len(right) else (i, left, 1)
            )
            p = pressures[exterior]
            # Reconstruct at the centres of the two fine subfaces.
            slope = (next_y(p) - previous_y(p)) / (4 * h)
            trace = np.empty_like(fine)
            trace[::2] = p - slope * h / 2
            trace[1::2] = p + slope * h / 2
            gradient = sign * (trace - fine) / (1.5 * h)
            if method == "cycle":
                # Only the odd part sees a third of the distance.
                jump = gradient[1::2] - gradient[::2]
                gradient[::2] -= jump
                gradient[1::2] += jump
            if method != "slope":
                # Each stripe returns to its two bounding coarse links.
                stripe = gradient[1::2] - gradient[::2]
                gy[exterior] += sign * (stripe + next_y(stripe)) / 16
        gx.append(gradient[: edges[i]])
    return np.vstack(divergence), np.vstack(
        gx + [row[:c] for c, row in zip(cells, gy, strict=True)]
    )


class SlabPressureModesTests(unittest.TestCase):
    def test_each_basis_column_matches_physical_periodic_mesh(self):
        for n, ky in ((16, 1), (24, 2), (16, -2)):
            for method in ("cycle", "span", "slope"):
                with self.subTest(n=n, ky=ky, method=method):
                    divergence, gradient = slab.system(n, ky, method)
                    expected_d, expected_g = physical_rows(n, ky, method)
                    np.testing.assert_allclose(
                        divergence, expected_d, atol=1e-14, rtol=0
                    )
                    np.testing.assert_allclose(gradient, expected_g, atol=2e-13, rtol=0)

    def test_exact_face_integrals_recover_cell_average_laplacian(self):
        # The continuum identity applies to all cells, even where a
        # coarse face receives two separate integrals from the fine grid.
        n, ky = 24, 2
        divergence, _ = physical_rows(n, ky, "span")
        for kx in (0, 1, -2):
            with self.subTest(kx=kx):
                mean, force, area = slab.exact(n, kx, ky, "span")
                self.assertAlmostEqual(area.sum(), 2 / n)
                integral = -4 * np.pi**2 * (kx**2 + ky**2) * area * mean
                np.testing.assert_allclose(
                    divergence @ force, integral, atol=1e-13, rtol=0
                )

    def test_returned_moments_restore_pressure_symmetry(self):
        # Nonzero transverse frequency removes the constant-pressure gauge.
        for method in slab.METHODS:
            with self.subTest(method=method):
                divergence, gradient = slab.system(16, 1, method)
                pressure = -divergence @ gradient
                adjoint = pressure.conj().T
                if method == "slope":
                    self.assertGreater(np.linalg.norm(pressure - adjoint), 1e-3)
                else:
                    np.testing.assert_allclose(pressure, adjoint, atol=1e-14, rtol=0)
                    self.assertGreater(np.linalg.eigvalsh(pressure).min(), 0.0)

    def test_matched_mass_accumulates_one_difference_per_coarse_pair(self):
        n, ky = 24, 2
        big = 2 / n
        phase = np.exp(2j * np.pi * ky * big)
        grid = slab.layers(n, "matched")
        _, _, reference, _ = slab.matrices(n, ky, "span")
        _, _, actual, _ = slab.matrices(n, ky, "matched")
        # Walk the exterior as one contiguous chain across x=0.
        # Its two ends neighbour fine cells and own split faces.
        exterior = [*range(len(grid) - n // 8, len(grid)), *range(n // 8)]
        rng = np.random.default_rng(177)
        u = rng.normal(size=len(actual)) + 1j * rng.normal(size=len(actual))
        x = [np.mean(u[grid[i].left]) for i in [*exterior, n // 8]]
        y = np.array([u[grid[i].top.start] for i in exterior])
        loss = big**2 * (
            sum(abs(np.diff(x)) ** 2) / 8
            + sum(abs((phase - 1) * y) ** 2) / 16
            + sum(abs(np.diff(y)) ** 2) / 16
        )
        self.assertAlmostEqual(np.vdot(u, (reference - actual) @ u), loss, places=14)
        self.assertGreater(np.linalg.eigvalsh(actual).min(), 0.0)

    def test_full_projection_removes_purely_transverse_uniform_mode(self):
        for method in ("uniform", "coarse"):
            (row,) = slab.measure(32, 1, method, [0])
            self.assertLess(row["acceleration_rms_m_s2"], 1e-12)
            self.assertGreater(row["raw_gradient_rms_m_s2"], 1e-5)
            self.assertEqual(row["projected_mean_rms_m_s2"], "")

    def test_constant_gauge_and_nyquist_are_outside_the_mode_study(self):
        for n, ky in ((8, 1), (17, 1), (16, 0), (16, -4), (16, 4)):
            with self.assertRaises(ValueError):
                slab.system(n, ky, "matched")


if __name__ == "__main__":
    unittest.main()
