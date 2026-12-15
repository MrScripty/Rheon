"""Flux admissibility, exact trial integrals and half-domain symmetry."""

import math
import unittest

try:
    import numpy as np
    from scipy import sparse
    from scipy.sparse.linalg import spsolve
    from bracket_inertia_flux import flux
except ModuleNotFoundError as error:
    if error.name not in ("numpy", "scipy"):
        raise
    flux = None


def bracket(full=False):
    x = np.array([0.0, 0.1, 0.21, 0.31, 0.42, 0.61, 0.79, 0.89, 1.0])
    y = np.array([0.0, 0.21, 0.42, 0.79, 1.0])
    z = np.array([0.0, 0.08, 0.28, 0.45, 0.5])
    if full:
        z = np.r_[z, 1 - z[-2::-1]]
    wet = np.ones((len(x) - 1, len(y) - 1, len(z) - 1), bool)
    slab = slice(2, -2 if full else None)
    wet[2:6, 1, slab] = False
    wet[2:4, 2, slab] = False
    return (x, y, z), wet


@unittest.skipIf(flux is None, "The trial flux requires NumPy and SciPy")
class FluxTests(unittest.TestCase):
    def check_trial(self, edges, fluid, solve):
        calls = []
        result = flux(edges, fluid, solve, observer=calls.append)
        self.assertEqual(len(calls), 1)
        self.assertTrue(
            all(type(v) is float and math.isfinite(v) for v in result.values())
        )
        faces = calls[0]
        self.assertEqual(len(faces), 3)
        for d, q in enumerate(faces):
            self.assertEqual(
                q.shape, tuple(n + (d == i) for i, n in enumerate(fluid.shape))
            )
            if d:
                self.assertFalse(q.take([0, -1], axis=d).any())
        dx, dy, dz = map(np.diff, edges)
        np.testing.assert_array_equal(faces[0][0], np.outer(dy, dz))
        for section in faces[0]:
            self.assertAlmostEqual(math.fsum(section.flat), edges[2][-1], delta=2e-15)
        # Integrate the affine velocity by two-point Gauss quadrature on
        # each cell. All three components may differ in sign and magnitude.
        energy = []
        for p in np.ndindex(fluid.shape):
            h = [a[i] for a, i in zip((dx, dy, dz), p)]
            outgoing = []
            for d, q in enumerate(faces):
                high = list(p)
                high[d] += 1
                a, b = q[p], q[tuple(high)]
                if not fluid[p]:
                    self.assertEqual((a, b), (0.0, 0.0))
                outgoing.extend((-a, b))
                area = h[(d + 1) % 3] * h[(d + 2) % 3]
                for sign in (-1, 1):
                    t = 0.5 + sign / math.sqrt(12)
                    speed = ((1 - t) * a + t * b) / area
                    energy.append(0.5 * math.prod(h) * speed**2)
            self.assertAlmostEqual(math.fsum(outgoing), 0.0, delta=3e-16)
        self.assertLess(result["max_imbalance_m2"], 3e-16)
        self.assertLess(result["outlet_error_m2"], 2e-15)
        self.assertAlmostEqual(result["energy_m3"], math.fsum(energy), delta=3e-14)
        self.assertAlmostEqual(
            result["upper_m3"], math.fsum(energy) - edges[2][-1], delta=3e-14
        )
        return result

    def test_empty_graded_duct_reproduces_the_linear_potential(self):
        for full in (False, True):
            edges, fluid = bracket(full)
            fluid.fill(True)

            def solve(matrix, rhs):
                self.assertTrue(sparse.isspmatrix_csr(matrix))
                self.assertEqual((matrix - matrix.T).nnz, 0)
                np.linalg.cholesky(matrix.toarray())
                pressure = spsolve(matrix, rhs)
                x = edges[0]
                expected = np.repeat(
                    1 - 0.5 * (x[1:] + x[:-1]), fluid.shape[1] * fluid.shape[2]
                )
                np.testing.assert_allclose(pressure, expected, atol=2e-14, rtol=0)
                return pressure

            result = self.check_trial(edges, fluid, solve)
            self.assertAlmostEqual(result["upper_m3"], 0.0, delta=2e-15)
            self.assertLess(result["max_correction_m2"], 1e-13)

    def test_reflected_bracket_doubles_energy_and_respects_section_bound(self):
        half = self.check_trial(*bracket(), spsolve)
        whole = self.check_trial(*bracket(full=True), spsolve)
        self.assertAlmostEqual(whole["upper_m3"], 2 * half["upper_m3"], delta=2e-14)
        # Every X section transports unit flux. Cauchy-Schwarz bounds
        # the energy in each prism below by length / open section area.
        minimum = 0.42 + 0.21 / (1 - 0.58 * 0.44) + 0.37 / (1 - 0.21 * 0.44)
        self.assertGreater(whole["energy_m3"], minimum)
        self.assertLess(whole["initial_max_imbalance_m2"], 1e-13)

    def test_zero_pressure_still_gives_a_conservative_trial_with_known_energy(self):
        edges, fluid = bracket()
        result = self.check_trial(edges, fluid, lambda a, b: np.zeros_like(b))
        # All throughput descends through the first X slab (length a)
        # and then flows horizontally through the lowest layer (height h).
        # Integrating the resulting linear profiles gives these three terms.
        a, h, height = 0.1, 0.08, 0.5
        speed = height / h
        horizontal = (
            a * (h * (1 + speed + speed**2) + height - h) / 3 + (1 - a) * h * speed**2
        )
        vertical = height * (height - h) ** 2 / (3 * a)
        correction = (1 - 2 * a / 3) * h * speed**2 + vertical
        self.assertAlmostEqual(result["energy_m3"], horizontal + vertical)
        self.assertAlmostEqual(result["correction_energy_m3"], correction)
        self.assertAlmostEqual(result["initial_max_imbalance_m2"], 0.37 * 0.2)
        self.assertAlmostEqual(result["max_correction_m2"], 0.37 * height)

    def test_tree_routes_around_a_blocked_lower_layer(self):
        edges, fluid = bracket()
        fluid[1, 1, 0] = False
        self.check_trial(edges, fluid, spsolve)
        self.check_trial(edges, fluid, lambda a, b: np.zeros_like(b))

    def test_disconnected_mask_rejected_before_solving(self):
        edges, fluid = bracket()
        fluid[3] = False
        with self.assertRaisesRegex(ValueError, "one connected fluid domain"):
            flux(edges, fluid, lambda *_: self.fail("solver ran on disconnected fluid"))

    def test_incompatible_grid_and_blocked_terminal_rejected_before_solving(self):
        edges, fluid = bracket()
        x, y, z = edges
        repeated = x.copy()
        repeated[3] = x[2]
        for grid, mask, error in (
            ((repeated, y, z), fluid, "increasing unit-box edges"),
            ((x, y, z * 0.75), fluid, "half or full Z extent"),
            (edges, fluid[1:], "boolean fluid cell mask"),
            (edges, fluid.astype(float), "boolean fluid cell mask"),
        ):
            with self.assertRaisesRegex(ValueError, error):
                flux(grid, mask, lambda *_: self.fail("invalid grid"))
        for plane in (0, -1):
            blocked = fluid.copy()
            blocked[plane] = False
            with self.assertRaisesRegex(ValueError, "clear inlet"):
                flux(edges, blocked, lambda *_: self.fail("blocked terminal"))

    def test_bad_trial_values_never_reach_observer(self):
        edges, fluid = bracket()
        for bad in (
            np.zeros(1),
            np.full(fluid.sum(), np.nan),
            np.ones(fluid.sum(), complex),
        ):
            with self.assertRaisesRegex(
                ValueError, "finite real potential per fluid cell"
            ):
                flux(
                    edges,
                    fluid,
                    lambda *_: bad,
                    observer=lambda _: self.fail("invalid output"),
                )


if __name__ == "__main__":
    unittest.main()
