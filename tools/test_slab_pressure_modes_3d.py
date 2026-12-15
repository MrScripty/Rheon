"""Independent checks on the periodic 3D pressure mode calculation."""

import unittest

import numpy as np

import slab_pressure_modes as planar
import slab_pressure_modes_3d as slab


def matched_mass(model):
    """Accumulate half volumes and coarse differences cell by cell."""
    grid = model.grid
    mass = np.zeros((model.faces, model.faces))
    basis = np.eye(model.faces)
    for i, cell in enumerate(grid):
        left, right = cell.left, grid[(i + 1) % len(grid)].left
        volume = cell.width**3
        for side in (left, right):
            # The full span owns four independent subface half masses.
            count = side.stop - side.start
            mass[side, side] += cell.width * model.big**2 / (2 * count) * np.eye(count)
        for faces in (cell.y, cell.z):
            mass[faces, faces] += volume * np.eye(faces.stop - faces.start)
        if cell.width == model.big:
            jump = basis[right].mean(axis=0) - basis[left].mean(axis=0)
            mass -= volume / 8 * np.outer(jump, jump)
            prev = grid[i - 1]
            for k, here, before in zip(
                model.transverse, (cell.y, cell.z), (prev.y, prev.z), strict=True
            ):
                # Squared difference of two unit phasors along this axis.
                mass[here, here] -= (
                    volume / 16 * 4 * np.sin(np.pi * k * cell.width) ** 2
                )
                if prev.width == model.big:
                    jump = basis[here.start] - basis[before.start]
                    mass -= volume / 16 * np.outer(jump, jump)
    return mass


def components(row, label):
    fields = ("mean", "variation", "y_stripe", "z_stripe", "checkerboard")
    return [row[f"{label}_{key}_rms_m_s2"] for key in fields]


class SlabPressure3DTests(unittest.TestCase):
    def test_each_planar_limit_recovers_2d_errors(self):
        for method in slab.METHODS:
            for n, kx, k in ((16, 3, 3), (24, -2, 1)):
                (plane,) = planar.measure(n, k, method, [kx])
                for ky, kz in ((k, 0), (0, k)):
                    with self.subTest(method=method, n=n, ky=ky, kz=kz):
                        (row,) = slab.measure(n, ky, kz, method, [kx])
                        for key, value in plane.items():
                            if "_rms_" in key:
                                if value == "":
                                    self.assertEqual(row[key], "")
                                else:
                                    self.assertAlmostEqual(row[key], value, delta=2e-12)

    def test_exact_face_integrals_recover_3d_laplacian(self):
        kx, ky, kz = 2, -1, 3
        for method in slab.METHODS:
            with self.subTest(method=method):
                model = slab.Slab(24, ky, kz, method)
                self.assertAlmostEqual(model.volume.sum(), (2 / 24) ** 2)
                p, force = model.exact(kx)
                laplace = -4 * np.pi**2 * (kx**2 + ky**2 + kz**2) * p
                np.testing.assert_allclose(
                    model.div @ force, laplace * model.volume, rtol=0, atol=1e-14
                )

    def test_matched_inverse_for_every_face_impulse(self):
        model = slab.Slab(24, -1, 3, "matched")
        mass = matched_mass(model)
        np.linalg.cholesky(mass)
        identity = np.eye(model.faces)
        np.testing.assert_allclose(
            mass @ model.inverse_mass(identity), identity, rtol=0, atol=2e-15
        )
        impulse = identity[:, model.grid[0].z.start]
        np.testing.assert_allclose(
            mass @ model.inverse_mass(impulse), impulse, rtol=0, atol=2e-15
        )

    def test_oblique_trace_uses_both_transverse_slopes_on_each_child(self):
        # Reconstruct pressure from actual four-neighbour differences,
        # independently of the adjoint construction used by the operator.
        n, ky, kz = 16, -1, 3
        big = 2 / n
        z, y = np.indices((n // 2, n // 2))
        phase = np.exp(2j * np.pi * big * (ky * y + kz * z))
        for method in ("span", "cycle", "slope"):
            with self.subTest(method=method):
                model = slab.Slab(n, ky, kz, method)
                p = np.random.default_rng(462).normal(size=model.cells)
                gradient = model.gradient() @ p
                for i, sign in ((2, -1), (-2, 1)):
                    left, right = model.grid[i - 1], model.grid[i]
                    coarse, fine = (left, right) if sign == -1 else (right, left)
                    pressure = p[coarse.cells.start] * phase
                    dy = (pressure[0, 1] - pressure[0, -1]) / (2 * big)
                    dz = (pressure[1, 0] - pressure[-1, 0]) / (2 * big)
                    offsets = np.array([-big / 4, big / 4])
                    trace = pressure[0, 0] + dy * offsets + dz * offsets[:, None]
                    jump = sign * (trace.ravel() - p[fine.cells])
                    distance = big / 4 if method == "cycle" else 3 * big / 4
                    expected = (
                        jump.mean() / (0.75 * big) + (jump - jump.mean()) / distance
                    )
                    np.testing.assert_allclose(
                        gradient[right.left], expected, atol=3e-14, rtol=0
                    )

    def test_a_zero_direction_loses_its_own_return_even_for_odd_fine_pressure(self):
        for ky, kz in ((0, 2), (2, 0)):
            for method in ("cycle", "span", "matched"):
                with self.subTest(method=method, ky=ky, kz=kz):
                    model = slab.Slab(16, ky, kz, method)
                    g = model.gradient()
                    # Either interface may receive from all four fine children.
                    for exterior, fine in (
                        (model.grid[1], model.grid[2]),
                        (model.grid[-2], model.grid[-3]),
                    ):
                        active, inactive = (
                            (exterior.y, exterior.z) if ky else (exterior.z, exterior.y)
                        )
                        np.testing.assert_array_equal(g[inactive], 0)
                        self.assertGreater(np.linalg.norm(g[active, fine.cells]), 0.1)

    def test_swap_transverse_axes_swaps_only_stripes(self):
        for method in ("cycle", "span", "matched", "slope"):
            with self.subTest(method=method):
                (a,) = slab.measure(24, -1, 3, method, [2])
                (b,) = slab.measure(24, 3, -1, method, [2])
                for metric in ("acceleration_rms_m_s2", "pressure_rms_pa"):
                    self.assertAlmostEqual(a[metric], b[metric], delta=1e-12)
                for label in ("raw", "projected"):
                    mean, odd, y, z, corner = components(a, label)
                    np.testing.assert_allclose(
                        components(b, label),
                        [mean, odd, z, y, corner],
                        atol=1e-12,
                        rtol=0,
                    )
                    self.assertAlmostEqual(odd**2, y**2 + z**2 + corner**2, delta=1e-12)
                    self.assertGreater(corner, 1e-4)

    def test_normal_mode_requires_gauge_and_real_field_norm(self):
        for method in slab.METHODS:
            with self.subTest(method=method):
                model = slab.Slab(16, 0, 0, method)
                u = np.full(model.faces, 1 + 2j)
                self.assertAlmostEqual(model.norm(u), np.sqrt(3))
                for row in slab.measure(16, 0, 0, method, [1, 3]):
                    self.assertLess(row["acceleration_rms_m_s2"], 1e-12)
                    self.assertGreater(row["raw_gradient_rms_m_s2"], 1e-4)
                    # Recover p from the overdetermined equations Gp=f.
                    # The minimum norm solution has zero *unweighted*
                    # mean, so shift it to the physical volume gauge.
                    target, force = model.exact(row["kx"])
                    p = np.linalg.lstsq(model.gradient().real, force.real, rcond=None)[
                        0
                    ]
                    p -= np.average(p, weights=model.volume)
                    rms = np.sqrt(
                        np.average((p - target.real) ** 2, weights=model.volume)
                    )
                    self.assertAlmostEqual(row["pressure_rms_pa"], rms, delta=2e-13)

    def test_adverse_diagonals_remain_in_grid_study(self):
        # These coarse cases get worse in the matched scheme, even
        # though the projected acceleration improves at higher density.
        for wave in ((3, 3, 0), (3, 0, 3), (3, 3, 3)):
            self.assertIn(wave, slab.WAVES)
            kx, ky, kz = wave
            for n in (16, 24, 32, 48):
                with self.subTest(wave=wave, n=n):
                    (span,) = slab.measure(n, ky, kz, "span", [kx])
                    (matched,) = slab.measure(n, ky, kz, "matched", [kx])
                    key = "acceleration_rms_m_s2"
                    self.assertEqual(matched[key] > span[key], n < 48)

    def test_constant_and_aliasing_inputs_are_rejected(self):
        for kx, ky, kz in ((0, 0, 0), (4, 1, 1), (1, -4, 1), (1, 1, 4)):
            with self.assertRaises(ValueError):
                list(slab.measure(16, ky, kz, "matched", [kx]))
        with self.assertRaises(TypeError):
            slab.system(16, 1, 1.5, "span")


if __name__ == "__main__":
    unittest.main()
