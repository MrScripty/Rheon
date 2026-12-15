"""Check aperture means by quadrature and loads against analytic integrals."""

import unittest

from pressure_split import geometry

try:
    import numpy as np
    import wet_projection_oracle as oracle
    from wet_projection_curl import fluxes
except ModuleNotFoundError as error:
    if error.name not in ("numpy", "scipy"):
        raise
    oracle = None


def integrate(n, shift, axis):
    """Split the whole face lattice at part planes, then sample subrectangles."""
    offset = shift / n
    breaks = (
        np.array([0.21, 0.42, 0.79]) + offset,
        [0.21, 0.42, 0.79],
        [0.28, 0.72],
    )
    samples, widths = [], []
    for d in range(3):
        if d == axis:
            samples.append(np.arange(1, n) / n)
            widths.append(np.ones(n - 1))
        else:
            edges = np.unique(np.r_[np.arange(n + 1) / n, breaks[d]])
            samples.append((edges[1:] + edges[:-1]) / 2)
            widths.append(n * np.diff(edges))
    coords = np.meshgrid(*samples, indexing="ij")
    x, y, z = coords
    blocked = (
        (x >= 0.21 + offset)
        & (x <= 0.79 + offset)
        & (y >= 0.21)
        & (y <= 0.79)
        & (z >= 0.28)
        & (z <= 0.72)
        & ((x <= 0.42 + offset) | (y <= 0.42))
    )
    weight = (~blocked) * np.prod(np.meshgrid(*widths, indexing="ij"), axis=0)
    derivative = oracle.G[axis] + np.tensordot(oracle.H[axis], coords, axes=1)
    bins = [(q * n).astype(int) for q in coords]
    planes = bins.pop(axis) - 1
    ids = np.ravel_multi_index((*bins, planes), (n, n, n - 1)).ravel()
    area = np.bincount(ids, weight.ravel())
    total = np.bincount(ids, (weight * derivative).ravel())
    return area, total[area > 0] / area[area > 0]


def force(row):
    return np.array([row[f"force_{d}_n"] for d in "xyz"])


@unittest.skipIf(oracle is None, "The sparse bracket projection needs NumPy and SciPy")
class ProjectionTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.results = {
            shift: {(r["case"], r["method"]): r for r in oracle.rows(32, shift)}
            for shift in (0.0, 0.25)
        }

    def test_aperture_gradients_by_subrectangle_quadrature(self):
        n = 32
        ids = np.arange(n**3).reshape((n, n, n))
        for shift in self.results:
            for axis in range(3):
                d = oracle.direction(n, shift, axis, ids)
                area, gradient = integrate(n, shift, axis)
                np.testing.assert_allclose(d.opening.ravel(), area, rtol=0, atol=1e-14)
                np.testing.assert_allclose(d.gradient, gradient, rtol=0, atol=2e-14)

    def test_hydrostatic_pressure_speed_and_force(self):
        for shift, rows in self.results.items():
            blocked, apertures = np.array(geometry(32, shift)).T
            for method, displaced in (
                ("mac", 0.08778 + blocked),
                ("prism", 31 / 32 - apertures),
                ("spread6", 0.08778),
                ("force6", 0.08778),
                ("diagonal6", 0.08778),
                ("distributed", 0.08778),
                ("balanced6", 0.08778),
            ):
                row = rows["hydro", method]
                self.assertLess(row["pressure_rms_pa"], 1e-12)
                self.assertLess(row["speed_max_m_s"], 1e-13)
                np.testing.assert_allclose(
                    force(row), -oracle.G * displaced, atol=1e-12, rtol=0
                )
            # The aperture transpose with ordinary staggered mass is
            # incompatible with the exact head on a nonplanar cut.
            self.assertGreater(rows["hydro", "adjoint"]["speed_max_m_s"], 1e-4)

    def test_prism_and_mac_share_pressure_but_have_different_reactions(self):
        for rows in self.results.values():
            self.assertEqual(len(rows), 16)
            for case in ("hydro", "flow"):
                mac = rows[case, "mac"]
                prism = rows[case, "prism"]
                for key in ("pressure_rms_pa", "speed_max_m_s", "speed_rms_m_s"):
                    self.assertAlmostEqual(mac[key], prism[key], places=13)
                self.assertGreater(np.linalg.norm(force(mac) - force(prism)), 1e-3)

    def test_nonuniform_load_and_aperture_speed(self):
        for shift, rows in self.results.items():
            # Integrate the linear pressure gradient over two disjoint arms.
            c1 = np.array([0.315 + shift / 32, 0.5, 0.5])
            c2 = np.array([0.605 + shift / 32, 0.315, 0.5])
            exact = (
                -0.21
                * 0.44
                * (
                    0.58 * (oracle.G + oracle.H @ c1)
                    + 0.37 * (oracle.G + oracle.H @ c2)
                )
            )
            errors = {}
            for method in oracle.METHODS:
                row = rows["flow", method]
                self.assertGreater(row["speed_rms_m_s"], 0)
                self.assertGreater(row["speed_max_m_s"], row["speed_rms_m_s"])
                errors[method] = np.linalg.norm(force(row) - exact)
            self.assertLess(errors["force6"], errors["spread6"])
            self.assertLess(
                errors["spread6"], min(errors[m] for m in ("mac", "prism", "adjoint"))
            )
            self.assertLess(errors["diagonal6"], errors["spread6"])
            self.assertLess(errors["balanced6"], errors["spread6"])

    def test_balanced_wall_moments_and_no_slip_quadratic(self):
        for w in (0.01, 0.17, 0.5, 0.69, 1.0):
            with self.subTest(w=w):
                x = w + np.arange(6)
                correction = oracle.balanced_correction(w)
                b = correction.sum(axis=0)
                self.assertTrue(np.all(1 + b > 0))
                # Orthogonality to every fourth difference establishes
                # minimum norm under the four moment constraints.
                np.testing.assert_allclose(np.diff(b, n=4), 0, atol=2e-13)
                np.testing.assert_allclose(
                    [b @ x**i for i in range(4)],
                    [w - 0.5, w * (w - 1) / 2, 0, 0],
                    rtol=0,
                    atol=2e-12,
                )
                # Each column lies in the span of constants and lines.
                np.testing.assert_allclose(
                    np.diff(correction, n=2, axis=0), 0, atol=2e-14
                )
                np.testing.assert_allclose(correction @ x**2, 0, atol=2e-13)
                np.testing.assert_allclose(correction.T @ x, b * x, rtol=0, atol=2e-14)

    def test_balanced_pressure_and_uniform_flow_on_mixed_apertures(self):
        n = 32
        ids = np.arange(n**3).reshape((n, n, n))
        for axis in range(3):
            d = oracle.direction(n, 0.25, axis, ids)
            flux, force_map, mass = oracle.maps([d], None, "balanced6")
            # On a constant velocity the projection retains only the unique
            # linear correction with the two force moments.
            expected = oracle.diagonal_mass(d, 6)
            np.testing.assert_allclose(
                flux @ np.ones_like(mass), expected, rtol=0, atol=2e-13
            )
            # Jumps of a quadratic pressure are linear along each ray.
            jumps = np.broadcast_to(np.arange(1, n) / n, d.opening.shape)[d.active]
            np.testing.assert_allclose(
                force_map.T @ jumps, mass * jumps, rtol=0, atol=2e-14
            )

    def test_both_diagonal_rules_use_six_links_at_32(self):
        for rows in self.results.values():
            for case in ("hydro", "flow"):
                fixed = rows[case, "diagonal6"]
                varying = rows[case, "distributed"]
                for field in ("pressure_rms_pa", "speed_rms_m_s", "speed_max_m_s"):
                    self.assertEqual(fixed[field], varying[field])
                np.testing.assert_array_equal(force(fixed), force(varying))

    def test_diagonal_mass_force_and_stencil_extent_at_64(self):
        n = 64
        ids = np.arange(n**3).reshape((n, n, n))
        x = oracle.direction(n, 0.25, 0, ids)
        for method, count in (("diagonal6", 6), ("sqrt", 8), ("distributed", 12)):
            flux, pressure, mass = oracle.maps([x], None, method)
            self.assertTrue(np.all(mass > 0))
            for operator in (flux, pressure):
                self.assertEqual(operator.nnz, len(mass))
                np.testing.assert_array_equal(operator.diagonal(), mass)
            # The two exterior halves are prescribed, with unit combined
            # weight and combined first moment 1/2 in each column.
            centre = (0.58 * 0.315 + 0.37 * 0.605) / 0.95 + 0.25 / n
            full = np.zeros_like(x.opening)
            full[x.active] = mass
            moment = full.sum(axis=0) @ (np.arange(1, n) / n)
            self.assertAlmostEqual(mass.sum() / n**3 + 1 / n, 1 - 0.08778)
            self.assertAlmostEqual(moment / n**3 + 0.5 / n, 0.5 - 0.08778 * centre)
            # A partially covered transverse square has 56% blocked
            # subarea. The full ray spans x=13.69 to 50.81 cells.
            i = np.arange(count)
            z = i - i.mean()
            correction = np.zeros(n - 1)
            for links, w in ((12 - i, 0.69), (50 + i, 0.19)):
                # Closed form of the minimum norm solution in the
                # orthogonal basis of constant and centred index.
                d = w - 0.5
                correction[links] = d / count + z * (-w * w / 2 - i.mean() * d) / (
                    z @ z
                )
            for j, fraction in ((13, 0.56), (20, 1.0)):
                column = j * n + 30
                expected = x.opening[column] + fraction * correction
                np.testing.assert_allclose(full[column], expected, rtol=0, atol=1e-14)

    def test_edge_circulation_closes_on_cut_and_aligned_cells(self):
        for n, shift in ((32, 0.25), (100, 0.0)):
            net = np.zeros((n, n, n))
            for d, flux in enumerate(fluxes(n, shift)):
                net += np.diff(flux, axis=d)
                self.assertGreater(np.max(np.abs(flux)) * n**2, 1e-3)
                self.assertFalse(np.any(np.take(flux, [0, n], axis=d)))
                middle = np.moveaxis(flux, d, 0)[1:-1]
                closed = np.moveaxis(oracle.bracket(n, shift, d), d, 0) == 0
                self.assertFalse(np.any(middle[closed]))
            self.assertLess(np.max(np.abs(net)), 1e-19)

    def test_startup_and_established_motion_have_the_same_mac_error(self):
        ramp = {r["method"]: r for r in oracle.rows(32, 0, ramp=True)}
        self.assertEqual(set(ramp), set(oracle.RAMP_METHODS))
        self.assertTrue(all(r["case"] == "ramp" for r in ramp.values()))
        steady = self.results[0]["flow", "mac"]
        for key in ("pressure_rms_pa", "speed_rms_m_s", "speed_max_m_s"):
            self.assertAlmostEqual(ramp["mac"][key], steady[key], delta=1e-12)
        np.testing.assert_allclose(force(ramp["mac"]), force(steady), rtol=0, atol=1e-12)
        # All three diagonal rules have six links at this resolution.
        for method in ("sqrt", "distributed"):
            self.assertEqual(ramp[method]["speed_rms_m_s"], ramp["diagonal6"]["speed_rms_m_s"])
        for method in ("diagonal6", "balanced6"):
            self.assertGreater(ramp[method]["speed_rms_m_s"], 3 * steady["speed_rms_m_s"])

    def test_rejects_short_stencil_and_unknown_shift(self):
        for args in ((16, 0), (32, 0.125)):
            with self.assertRaises(ValueError):
                list(oracle.rows(*args))


if __name__ == "__main__":
    unittest.main()
