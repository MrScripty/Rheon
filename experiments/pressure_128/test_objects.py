"""Independent pressure checks for the open channel with immersed solids."""

import unittest

import numpy as np

from objects import CASES, check, scene, solve


class ObjectTests(unittest.TestCase):
    def test_empty_channel_recovers_plug_flow_and_half_cell_outlet(self):
        n = 16
        density, solid, rhs = scene(n, "sphere")
        solid.fill(False)
        pressure, details = solve(density, solid, rhs)
        self.assertEqual(details["correction_faces"], 0)
        line = 1 - (np.arange(n) + 0.5) / n
        np.testing.assert_allclose(
            pressure, np.broadcast_to(line[:, None, None], density.shape), atol=1e-13, rtol=0
        )
        velocity, _ = check(density, solid, rhs, pressure)
        for field, expected in zip(velocity, (1, 0, 0)):
            np.testing.assert_allclose(field, expected, atol=1e-12, rtol=0)

    def test_solid_crossing_density_jump_matches_dense_fluid_equations(self):
        n = 6
        density, solid, rhs = scene(n, "layers")
        # Assemble rows using only fluid neighbours. No fictitious extension,
        # contrast formula, transforms or shared pressure stencil.
        cells = [p for p in np.ndindex(solid.shape) if not solid[p]]
        index = {p: i for i, p in enumerate(cells)}
        matrix = np.zeros((len(cells), len(cells)))
        for p, i in index.items():
            for axis in range(3):
                for step in (-1, 1):
                    q = list(p)
                    q[axis] += step
                    q = tuple(q)
                    if q in index:
                        weight = 2 / (n * (density[p] + density[q]))
                        matrix[i, i] += weight
                        matrix[i, index[q]] -= weight
                    elif q[0] == n:
                        matrix[i, i] += 2 / (n * density[p])
        expected = np.linalg.solve(matrix, rhs[~solid])
        pressure, _ = solve(density, solid, rhs)
        np.testing.assert_allclose(pressure[~solid], expected, atol=1e-9, rtol=0)
        np.testing.assert_array_equal(pressure[solid], 0)

    def test_scenes_conserve_flow_and_block_normal_velocities(self):
        for name in CASES:
            with self.subTest(case=name):
                inputs = scene(16, name)
                pressure, _ = solve(*inputs)
                velocity, metrics = check(*inputs, pressure)
                self.assertAlmostEqual(metrics["outlet_m3_s"], 1.0, places=11)
                for p in np.argwhere(inputs[1]):
                    for axis in range(3):
                        high = p.copy()
                        high[axis] += 1
                        self.assertEqual(velocity[axis][tuple(p)], 0)
                        self.assertEqual(velocity[axis][tuple(high)], 0)

    def test_rejects_disconnected_pocket_without_a_pressure_reference(self):
        density, solid, rhs = scene(16, "sphere")
        solid[7, 8, 8] = False
        with self.assertRaisesRegex(ValueError, "disconnected fluid"):
            solve(density, solid, rhs)

    def test_missing_pressure_cannot_pass_the_physical_check(self):
        inputs = scene(16, "baffle")
        with self.assertRaisesRegex(ValueError, "blocked projection failed"):
            check(*inputs, np.zeros_like(inputs[0]))


if __name__ == "__main__":
    unittest.main()
