"""Independent checks of the fitted dual pressure and conservative flux."""

from itertools import product
import unittest
from unittest.mock import patch

try:
    import numpy as np
    import bracket_inertia_dual as ref
except ModuleNotFoundError as error:
    if error.name not in ("numpy", "scipy"):
        raise
    ref = None


def fixture():
    edges = (
        np.array([0, 0.125, 0.33, 0.55, 0.78, 1]),
        np.array([0, 0.12, 0.32, 0.62, 0.85, 1]),
        np.array([0, 0.14, 0.31, 0.5]),
    )
    wet = np.ones((5, 5, 3), dtype=bool)
    wet[2:4, 2:4, 1:] = False
    return edges, wet


def quadrature(edges, wet, d, mask, r, faces):
    """Test every nodal weak equation and the L² field decomposition."""
    signs = np.array(list(product((-1, 1), repeat=3)))
    corners = (signs + 1) // 2
    residual = np.zeros_like(r)
    orthogonal = defect = source = 0.0
    widths = tuple(map(np.diff, edges))
    for cell in np.argwhere(wet):
        nodes = tuple((cell + corners).T)
        h = np.array([w[i] for w, i in zip(widths, cell)])
        volume = np.prod(h)
        b = np.eye(3)[d] * mask[tuple(cell)]
        source += volume * (b @ b)
        lo = np.array([q[tuple(cell)] for q in faces])
        hi = np.array([q[tuple(cell + e)] for q, e in zip(faces, np.eye(3, dtype=int))])
        for t in signs / np.sqrt(3):
            weights = (1 + signs * t) / 2
            grad = np.empty_like(weights)
            for a in range(3):
                other = np.delete(weights, a, axis=1)
                grad[:, a] = signs[:, a] * np.prod(other, axis=1) / h[a]
            dr = r[nodes] @ grad
            u = ((1 - t) * lo + (1 + t) * hi) * h / (2 * volume)
            residual[nodes] += (grad @ (dr - b)) * (volume / 8)
            orthogonal += (dr @ u) * (volume / 8)
            defect += np.sum((u + dr - b) ** 2) * (volume / 8)
    return residual[:-1], orthogonal, defect, source


def jump_error(edges, wet, d, mask, faces):
    """Check that line integrals of b - T on all open links are potential jumps.

    Recover the overdetermined cell potential from face data alone, with
    zero trace on the outlet. Half-cell lengths matter on the graded grid.
    """
    cells = list(zip(*np.where(wet)))
    index = {cell: i for i, cell in enumerate(cells)}
    widths = tuple(map(np.diff, edges))
    rows, jumps = [], []
    for cell in cells:
        for a, q in enumerate(faces):
            other = list(cell)
            other[a] += 1
            other = tuple(other)
            outlet = a == 0 and other[0] == wet.shape[0]
            if other not in index and not outlet:
                continue
            row = np.zeros(len(cells))
            row[index[cell]] = -1
            if not outlet:
                row[index[other]] = 1
            area = np.prod([h[cell[j]] for j, h in enumerate(widths) if j != a])
            speed = q[other] / area
            jump = 0.0
            for p in (cell,) if outlet else (cell, other):
                acceleration = float(a == d and mask[p])
                jump += 0.5 * widths[a][p[a]] * (acceleration - speed)
            rows.append(row)
            jumps.append(jump)
    p = np.linalg.lstsq(rows, jumps, rcond=None)[0]
    return np.max(abs(np.asarray(rows) @ p - jumps))


@unittest.skipIf(ref is None, "The dual trial fields need NumPy and SciPy")
class DualTests(unittest.TestCase):
    def check_flux(self, wet, faces):
        self.assertEqual(len(faces), 3)
        self.assertAlmostEqual(faces[0][-1].sum(), 0.0, delta=2e-15)
        for a, q in enumerate(faces):
            self.assertEqual(
                q.shape, tuple(n + (a == j) for j, n in enumerate(wet.shape))
            )
            self.assertFalse(q.take(0, axis=a).any())
            if a != 0:
                self.assertFalse(q.take(-1, axis=a).any())
        for cell in np.ndindex(wet.shape):
            balance = 0.0
            for a, q in enumerate(faces):
                high = list(cell)
                high[a] += 1
                pair = q[cell], q[tuple(high)]
                if not wet[cell]:
                    self.assertEqual(pair, (0.0, 0.0))
                balance += pair[1] - pair[0]
            self.assertAlmostEqual(balance, 0.0, delta=2e-15)

    def test_empty_duct_axial_slab_is_a_pure_gradient(self):
        edges, wet = fixture()
        wet.fill(True)
        mask = np.zeros_like(wet)
        mask[1:4] = True
        r, faces = ref.dual(edges, wet, 0, mask)
        head = np.clip(edges[0], 0.125, 0.78) - 0.78
        exact = np.broadcast_to(head[:, None, None], (6, 6, 4))
        np.testing.assert_allclose(r, exact, atol=2e-14, rtol=0)
        self.check_flux(wet, faces)
        for q in faces:
            np.testing.assert_allclose(q, 0, atol=2e-15)

    def test_tangential_sources_on_graded_internal_walls(self):
        edges, wet = fixture()
        for d in (0, 1):
            with self.subTest(direction=d):
                mask = np.zeros_like(wet)
                np.moveaxis(mask, d, 0)[1:4, 1, 1:] = True
                r, faces = ref.dual(edges, wet, d, mask)
                self.assertEqual(r.shape, (6, 6, 4))
                self.assertFalse(r[-1].any())
                self.assertEqual(r[3, 3, 2], 0.0)
                self.check_flux(wet, faces)
                self.assertGreater(np.max(abs(faces[0][-1])), 1e-5)
                self.assertLess(jump_error(edges, wet, d, mask, faces), 2e-13)
                residual, cross, defect, norm = quadrature(
                    edges, wet, d, mask, r, faces
                )
                self.assertLess(np.max(abs(residual)), 2e-14)
                self.assertAlmostEqual(cross, 0.0, delta=2e-15)
                self.assertLess(defect, 0.7 * norm)

    def test_nonconverged_trial_is_balanced_without_crossing_walls(self):
        for overhang in (False, True):
            edges, wet = fixture()
            if overhang:
                wet[3, 3, 2] = True
            mask = np.zeros_like(wet)
            mask[1, 1:4, 1:] = True
            # Use the load itself as a deliberately inaccurate trial. A
            # zero trial can cancel the entire source along the tree.
            with patch.object(ref, "solve", side_effect=lambda a, b, **kw: b):
                _, faces = ref.dual(edges, wet, 1, mask)
            self.check_flux(wet, faces)
            self.assertGreater(max(np.max(abs(q)) for q in faces), 1e-4)

    def test_empty_source_is_zero_and_dry_sources_are_invalid(self):
        edges, wet = fixture()
        mask = np.zeros_like(wet)
        r, faces = ref.dual(edges, wet, 1, mask)
        self.assertFalse(r.any() or any(q.any() for q in faces))
        with self.assertRaisesRegex(ValueError, "^Expected source direction 0 or 1$"):
            ref.dual(edges, wet, 2, mask)
        mask[2, 2, 2] = True
        with self.assertRaisesRegex(
            ValueError, "^Expected a boolean source mask contained in fluid$"
        ):
            ref.dual(edges, wet, 0, mask)
