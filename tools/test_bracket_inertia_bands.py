"""Independent clipped quadrature and direct unit-acceleration pressure solves."""

from itertools import product
import math
import unittest
from unittest.mock import patch

try:
    import numpy as np

    import bracket_inertia_bands as bands
    import test_bracket_inertia_recovery as sample
    from test_bracket_inertia_potential import _integrate_by_gauss
except ModuleNotFoundError as error:
    if error.name not in ("numpy", "scipy"):
        raise
    bands = None


def _sources():
    """Physical acceleration vectors and support in the full one-metre duct."""
    for h in (1 / 32, 1 / 128):
        yield ("x", h), (0, -1, 0), [((0.21 - h, 0.21), (0.5, 0.75), (0.3125, 0.6875))]
        yield ("y", h), (-1, 0, 0), [((0.25, 0.75), (0.21 - h, 0.21), (0.3125, 0.6875))]
        yield (
            ("z", h),
            (-1, 0, 0),
            [
                ((0.25, 0.75), (0.25, 0.375), (0.28 - h, 0.28)),
                ((0.25, 0.75), (0.25, 0.375), (0.72, 0.72 + h)),
            ],
        )


def _pieces(edges, boxes):
    """Intersect each physical cell with the support, without a search index."""
    for cell in np.ndindex(*(len(e) - 1 for e in edges)):
        left = np.array([e[i] for i, e in zip(cell, edges)])
        right = np.array([e[i + 1] for i, e in zip(cell, edges)])
        for box in boxes:
            low, high = np.array(box).T
            a, b = np.maximum(left, low), np.minimum(right, high)
            if np.all(a < b):
                yield cell, right - left, (a + b) / 2 - left, b - a


def _source_load(edges, force, boxes):
    """Direct weak source integral against each Q1 basis gradient."""
    load = np.zeros(tuple(map(len, edges)))
    for cell, h, midpoint, span in _pieces(edges, boxes):
        # Each component is multilinear, so the clipped-cell centroid
        # gives its exact average, including on the narrowest supports.
        for corner in product(range(2), repeat=3):
            basis = np.where(corner, midpoint / h, 1 - midpoint / h)
            gradient = [
                (2 * side - 1) * np.prod(np.delete(basis, axis)) / h[axis]
                for axis, side in enumerate(corner)
            ]
            node = tuple(np.add(cell, corner))
            load[node] += np.prod(span) * np.dot(gradient, force)
    return load


def _pressure_reaction(field, fluid, edges):
    """Integrate pressure over wet-solid X interfaces, positive toward the solid."""
    sign = fluid[:-1].astype(int) - fluid[1:].astype(int)
    dy, dz = map(np.diff, edges[1:])
    total = 0.0
    for i, j, k in zip(*np.nonzero(sign)):
        mean = field[i + 1, j : j + 2, k : k + 2].mean()
        total += sign[i, j, k] * mean * dy[j] * dz[k]
    return total


@unittest.skipIf(bands is None or sample.recovery is None, "Bands need NumPy and SciPy")
class BandTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        # Small direct solves exercise the real two-field reference without AMG.
        cls.n, cls.grading = 2, 1.75
        cls.edges, cls.fluid = bands.fitted_grid(cls.n, cls.grading)
        fields = {}
        cls.trial = bands.evaluate(
            cls.n,
            cls.grading,
            on_potential=lambda *args: fields.update(p=args),
            on_flux=lambda *args: fields.update(q=args),
        )
        cls.p, cls.q = fields["p"], fields["q"]

    def test_clipped_modal_integrals_and_physical_derivatives(self):
        edges = (
            np.array([0, 0.2, 0.55, 1]),
            np.array([0, 0.35, 1]),
            np.array([0, 0.08, 0.38, 0.5]),
        )
        box = ((0.11, 0.83), (0.35, 0.9), (0.19, 0.27))
        band = bands.Band(edges, box)
        field = np.cos(np.arange(18)).reshape(3, 2, 3)
        points, weights = sample.quadrature()
        pieces = []
        for cell, h, mid, width in _pieces(edges, [box]):
            t = (mid[:, None] + width[:, None] * points / 2) / h[:, None]
            value = (np.ones_like(t), 2 * t - 1, 6 * t**2 - 6 * t + 1)
            deriv = (None, 2 / h[:, None], (12 * t - 6) / h[:, None])
            pieces.append((value, deriv, field[cell] * np.prod(width)))
        for indices in product(range(3), repeat=3):
            for axis in (None, 0, 1, 2):
                if axis is not None and not indices[axis]:
                    continue
                total = 0.0
                for value, deriv, factor in pieces:
                    samples = math.prod(
                        (deriv if d == axis else value)[k][d]
                        for d, k in enumerate(indices)
                    )
                    total += factor * np.dot(
                        weights, np.broadcast_to(samples, weights.shape)
                    )
                with self.subTest(mode=indices, derivative=axis):
                    actual = band.integrate(field, indices, axis)
                    self.assertAlmostEqual(actual, 2 * total, delta=2e-15)

    def test_reciprocity_matches_full_duct_pressure_on_the_solid(self):
        # Disable polynomial enrichment only for this Q1 reciprocity check.
        # The independent solve below prescribes each body acceleration,
        # with zero inlet perturbation and zero outlet pressure.
        def linear(_n, _grading, *, on_potential, on_flux):
            on_potential(*self.p[:-1], 0.0)
            on_flux(*self.q[:-1], 0.0)
            return {"width_m3": self.trial["rt0_m3"] - self.trial["q1_m3"]}

        with patch.object(bands, "evaluate", linear):
            rows = list(bands.reference(self.n, self.grading))
        predicted = {(r["normal"], r["depth_m"]): r for r in rows}
        self.assertEqual(len(rows), 6)
        x, y, z = self.edges
        edges = (x, y, np.r_[z, 1 - z[-2::-1]])
        wet = np.concatenate((self.fluid, self.fluid[:, :, ::-1]), axis=2)
        free, matrix, _ = _integrate_by_gauss(edges, wet)
        for key, acceleration, boxes in _sources():
            with self.subTest(band=key):
                load = _source_load(edges, acceleration, boxes)
                pressure = np.zeros_like(load)
                pressure[free] = np.linalg.solve(matrix, load[free])
                reaction = _pressure_reaction(pressure, wet, edges)
                self.assertGreater(abs(reaction), 1e-6)
                self.assertAlmostEqual(
                    predicted[key]["potential_n"], reaction, delta=3e-15
                )

    def _velocities(self, points):
        h = np.ix_(*map(np.diff, self.edges))

        def pressure(t):
            return sample.pressure(self.p[:2], t, self.p[2])

        potential = np.stack(
            [
                -sample.differentiate(pressure, points, d, width)
                for d, width in enumerate(h)
            ],
            axis=-1,
        )
        return potential, sample.velocity(self.q[:3], points, self.q[3])

    def test_enriched_intervals_from_independent_point_samples(self):
        points, weights = sample.quadrature()
        p, q = self._velocities(points)
        volume = math.prod(np.ix_(*map(np.diff, self.edges))) * self.fluid
        gap = 2 * np.sum(volume * (np.sum((p - q) ** 2, axis=-1) @ weights))
        rows = list(bands.reference(self.n, self.grading))
        self.assertEqual(len(rows), 6)
        records = {(r["normal"], r["depth_m"]): r for r in rows}
        for key, acceleration, boxes in _sources():
            row = records[key]
            expected = np.zeros(2)
            for cell, h, mid, span in _pieces(self.edges, boxes):
                local = (2 * mid[:, None] + span[:, None] * points) / h[:, None] - 1
                for i, velocity in enumerate(self._velocities(local)):
                    response = ([1, 0, 0] - velocity[cell]) @ acceleration
                    expected[i] += 2 * np.prod(span) * (weights @ response)
            full_volume = sum(math.prod(b - a for a, b in box) for box in boxes)
            radius = math.sqrt(gap * full_volume) / 2
            with self.subTest(band=key):
                self.assertEqual(
                    (row["divisions"], row["grading"]), (self.n, self.grading)
                )
                self.assertAlmostEqual(row["volume_m3"], full_volume, delta=2e-17)
                self.assertAlmostEqual(row["gap_m3"], gap, delta=3e-14)
                self.assertAlmostEqual(row["potential_n"], expected[0], delta=2e-15)
                self.assertAlmostEqual(row["flux_n"], expected[1], delta=2e-15)
                self.assertAlmostEqual(
                    row["lower_n"], expected.mean() - radius, delta=3e-15
                )
                self.assertAlmostEqual(
                    row["upper_n"], expected.mean() + radius, delta=3e-15
                )

    def test_solid_intersection_and_inconsistent_fields_are_rejected(self):
        wet = self.fluid.copy()
        wet[1, 4, 3] = False
        with (
            patch.object(bands, "fitted_grid", return_value=(self.edges, wet)),
            self.assertRaisesRegex(ValueError, "^Acceleration support cuts the solid$"),
        ):
            list(bands.reference(self.n, self.grading))

        def zero_gap(_n, _grading, *, on_potential, on_flux):
            on_potential(*self.p)
            on_flux(*self.q)
            return {"width_m3": 0.0}

        with (
            patch.object(bands, "evaluate", zero_gap),
            self.assertRaisesRegex(
                ArithmeticError, "^Inconsistent fields for this band$"
            ),
        ):
            list(bands.reference(self.n, self.grading))


if __name__ == "__main__":
    unittest.main()
