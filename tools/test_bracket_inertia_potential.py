"""Analytic and independently integrated controls for the pressure trial."""

from itertools import product
import math
import unittest

try:
    import numpy as np
    from scipy.sparse import isspmatrix_csr
    from scipy.sparse.linalg import spsolve

    from bracket_inertia_potential import potential
except ModuleNotFoundError as error:
    if error.name not in ("numpy", "scipy"):
        raise
    potential = None


def _half_duct():
    edges = (
        np.array([0, 0.17, 0.37, 0.6, 0.91, 1]),
        np.array([0, 0.18, 0.4, 0.83, 1]),
        np.array([0, 0.08, 0.24, 0.5]),
    )
    fluid = np.ones((5, 4, 3), dtype=bool)
    fluid[1:3, 1:3, 1:] = False
    fluid[2:4, 2:3, 1:] = False
    return edges, fluid


def _integrate_by_gauss(edges, fluid):
    """Assemble dense element matrices by sampling physical basis gradients."""
    nodes = np.arange(math.prod(map(len, edges))).reshape(tuple(map(len, edges)))
    matrix = np.zeros((nodes.size, nodes.size))
    load = np.zeros(nodes.size)
    signs = np.array(list(product((-1, 1), repeat=3)))
    local = (signs + 1) // 2
    points = signs / math.sqrt(3)
    widths = list(map(np.diff, edges))
    for cell in np.argwhere(fluid):
        indices = nodes[tuple((cell + local).T)]
        h = np.array([w[i] for w, i in zip(widths, cell)])
        for point in points:
            basis = (1 + point * signs) / 2
            grad = np.empty_like(basis)
            for axis in range(3):
                transverse = np.delete(basis, axis, axis=1)
                grad[:, axis] = signs[:, axis] / h[axis] * np.prod(transverse, axis=1)
            matrix[np.ix_(indices, indices)] += (grad @ grad.T) * (np.prod(h) / 8)
            if cell[0] == 0 and point[0] < 0:
                trace = (1 + np.array([-1, *point[1:]]) * signs) / 2
                load[indices] += np.prod(trace, axis=1) * h[1] * h[2] / 4
    free = (matrix.diagonal() > 0).reshape(nodes.shape)
    free[-1] = False
    return free, matrix[np.ix_(nodes[free], nodes[free])], load[nodes[free]]


@unittest.skipIf(potential is None, "The potential reference needs NumPy and SciPy")
class PotentialTests(unittest.TestCase):
    def test_empty_duct_recovers_unit_flux_and_linear_pressure(self):
        for height in (0.5, 1.0):
            with self.subTest(height=height):
                (x, y, z), fluid = _half_duct()
                fields = []
                result = potential(
                    (x, y, z * 2 * height),
                    np.ones_like(fluid),
                    spsolve,
                    observer=fields.append,
                )
                (q,) = fields
                exact = np.broadcast_to(1 - x[:, None, None], (6, 5, 4))
                np.testing.assert_allclose(q, exact, rtol=0, atol=2e-13)
                self.assertAlmostEqual(result["inlet_m3"], height, places=13)
                self.assertAlmostEqual(result["energy_m3"], height, places=13)
                self.assertAlmostEqual(result["lower_m3"], 0, places=13)

    def test_masked_matrix_load_and_arbitrary_trial_match_gauss_quadrature(self):
        edges, fluid = _half_duct()
        free, stiffness, load = _integrate_by_gauss(edges, fluid)
        self.assertFalse(free[2, 2, 2])
        self.assertTrue(free[2, 2, 1])
        trial = np.sin(0.73 * np.arange(load.size))

        def solve(matrix, rhs):
            self.assertTrue(isspmatrix_csr(matrix))
            self.assertTrue(matrix.has_canonical_format)
            self.assertEqual((matrix - matrix.T).nnz, 0)
            np.testing.assert_allclose(matrix.toarray(), stiffness, rtol=0, atol=2e-15)
            np.testing.assert_allclose(rhs, load, rtol=0, atol=2e-16)
            np.linalg.cholesky(matrix.toarray())
            return trial

        fields = []
        result = potential(edges, fluid, solve, observer=fields.append)
        (q,) = fields
        np.testing.assert_array_equal(q[free], trial)
        np.testing.assert_array_equal(q[~free], 0)
        inlet = float(load @ trial)
        energy = float(trial @ stiffness @ trial)
        self.assertAlmostEqual(result["inlet_m3"], inlet, places=14)
        self.assertAlmostEqual(result["energy_m3"], energy, places=12)
        self.assertAlmostEqual(result["lower_m3"], 2 * inlet - energy - 0.5, places=12)
        self.assertLess(result["lower_m3"], 0)

    def test_solid_volume_trial_bound_refinement_and_symmetry(self):
        edges, fluid = _half_duct()
        x, y, z = edges
        # For q=1-x the linear term retains the full duct inlet while
        # the gradient energy loses exactly the volume of the solid.
        solid = ((0.6 - 0.17) * (0.83 - 0.18) + (0.91 - 0.6) * (0.83 - 0.4)) * (
            0.5 - 0.08
        )
        free, _, _ = _integrate_by_gauss(edges, fluid)
        linear = np.broadcast_to(1 - x[:, None, None], free.shape)[free]
        trial = potential(edges, fluid, lambda _a, _b: linear)
        self.assertAlmostEqual(trial["lower_m3"], solid, places=14)

        coarse = potential(edges, fluid, spsolve)
        self.assertGreater(coarse["lower_m3"], solid)
        self.assertAlmostEqual(coarse["energy_m3"], coarse["inlet_m3"], places=13)
        refined = tuple(np.sort(np.r_[a, (a[1:] + a[:-1]) / 2]) for a in edges)
        cells = fluid
        for axis in range(3):
            cells = np.repeat(cells, 2, axis=axis)
        self.assertGreater(
            potential(refined, cells, spsolve)["lower_m3"], coarse["lower_m3"]
        )

        mirrored = np.concatenate((fluid, fluid[:, :, ::-1]), axis=2)
        full = potential((x, y, np.r_[z, 1 - z[-2::-1]]), mirrored, spsolve)
        for key in ("lower_m3", "energy_m3", "inlet_m3"):
            self.assertAlmostEqual(full[key], 2 * coarse[key], places=13)

    def test_invalid_grid_or_mask_fails_before_solve(self):
        edges, fluid = _half_duct()
        x, y, z = edges
        invalid = [
            ((x, y), fluid, "expected three axes in XYZ order"),
            ((x[:, None], y, z), fluid, "expected one-dimensional real grid edges"),
            ((x, y, z * 0.5), fluid, "expected a unit duct or its lower Z half"),
        ]
        for edge in (0.0, -1.0, np.nan, np.inf):
            bad = x.copy()
            bad[1] = edge
            invalid.append(
                (
                    (bad, y, z),
                    fluid,
                    "grid edges must be finite and strictly increasing",
                )
            )
        for mask in (fluid[:, :, :-1], fluid.astype(int)):
            invalid.append(
                (edges, mask, "expected a boolean fluid mask matching the XYZ cells")
            )
        for plane in (0, -1):
            mask = fluid.copy()
            mask[plane, 0, 0] = False
            invalid.append((edges, mask, "inlet and outlet layers must be fluid"))
        blocked = fluid.copy()
        blocked[2] = False
        invalid.append(
            (edges, blocked, "fluid cells must form one face-connected region")
        )
        for grid, mask, message in invalid:
            with (
                self.subTest(message=message),
                self.assertRaisesRegex(ValueError, f"^{message}$"),
            ):
                potential(
                    grid, mask, lambda *_: self.fail("invalid domain reached solver")
                )

    def test_invalid_trial_is_rejected_before_observation(self):
        edges, fluid = _half_duct()
        for corrupt in (
            lambda b: b[:-1],
            lambda b: b[:, None],
            lambda b: b + 1j,
            lambda b: np.full_like(b, np.nan),
            lambda b: np.full_like(b, np.inf),
        ):
            with self.assertRaisesRegex(
                ValueError, "^expected a finite real potential per free node$"
            ):
                potential(
                    edges,
                    fluid,
                    lambda _a, b: corrupt(b),
                    observer=lambda _: self.fail("invalid field reached observer"),
                )


if __name__ == "__main__":
    unittest.main()
