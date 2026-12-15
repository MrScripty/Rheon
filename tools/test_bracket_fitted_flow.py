"""Conservation and constitutive checks independent of a production trace."""

import tempfile
import unittest
from pathlib import Path

import numpy as np

from bracket_fitted_flow import Flow
from bracket_fitted_reference import grid, inlet, simulate


def _inner(model, x, y):
    """Dual kinetic energy pairing on free faces only."""
    return sum(
        float(np.sum(a[w > 0] * b[w > 0] / w[w > 0]))
        for a, b, w in zip(x, y, model.inverse, strict=True)
    )


class FittedFlowTests(unittest.TestCase):
    def test_grid_first_layer_and_exact_solid(self):
        for count, first in [(3, 0.0001), (6, 0.001), (10, 0.0005)]:
            edges, wet = grid(count, first)
            self.assertEqual(wet.shape, (6 * count, 6 * count, 2 * count))
            for axis in edges:
                self.assertAlmostEqual(min(np.diff(axis)), first)
            dx, dy, dz = np.ix_(*(np.diff(e) for e in edges))
            vol = np.sum((dx * dy * dz)[~wet])
            self.assertAlmostEqual(2 * vol, 0.08778)
        for count, width, steps in [
            (0, 2.0, 64),
            (4, 0.0, 48),
            (6, 1.0, 8),
            (12, 1.0, 101),
            (6, 100, 10),
        ]:
            with self.assertRaises(ValueError):
                simulate(count, width, steps)

    def test_exact_transient_plug_in_uneven_empty_duct(self):
        # Independent affine pressure p = (1-x) du/dt and spatially
        # uniform normal velocity hold also for the half outlet volume.
        edges = tuple(
            np.array(e)
            for e in ([0, 0.05, 0.15, 0.37, 1], [0, 0.05, 0.8, 1], [0, 0.4, 0.7, 1])
        )
        flow = Flow(edges, np.ones((4, 3, 3), bool))
        state = flow.rest
        for start, middle, end in [
            (0.0, 0.02, 0.044),
            (0.044, 0.05, 0.1),
            (0.1, 0.1, 0.1),
            (0.1, 0.08, 0.05),
        ]:
            dt = 0.0005
            pa = []
            state, row = flow.step(
                state, dt, middle, end, observe=lambda _, p: pa.append(p)
            )
            expected = (1 - (edges[0][1:] + edges[0][:-1]) / 2) * (end - start) / dt
            np.testing.assert_allclose(
                pa[0], np.broadcast_to(expected[:, None, None], pa[0].shape), atol=3e-11
            )
            np.testing.assert_allclose(state[0], end, atol=1e-13)
            for q in state[1:]:
                np.testing.assert_allclose(q, 0, atol=1e-13)
            for key in (
                "momentum_n",
                "pressure_n",
                "shear_n",
                "constrained_n",
                "closure_n",
            ):
                self.assertLess(abs(row[key]), 3e-11)

    def test_exact_affine_pressure_on_closed_bracket(self):
        edges, wet = grid(4, 0.004)
        flow = Flow(edges, wet)
        x, y, z = np.ix_(*((e[:-1] + e[1:]) / 2 for e in edges))
        for offset in (0.0, 93.0):
            p = offset + 3 * x - 4 * y + z
            self.assertAlmostEqual(
                flow.pressure_force(p, True), -3 * 0.08778, places=12
            )

    def test_shear_has_two_terms_in_a_one_cell_gap(self):
        # Test just the transverse edge operator, including a one-cell gap.
        # The active sample owns dx=1/2 and reaches each wall at dy/2.
        edges = (np.array([0, 0.5, 1]), np.linspace(0, 1, 4), np.array([0, 1]))
        from bracket_fitted_flow import Edge, _faces

        for rows, expected in [([0, 1, 0], 6.0), ([0, 1, 1], 3.0)]:
            wet = np.broadcast_to(np.array(rows, dtype=bool)[None, :, None], (2, 3, 1))
            stencil = Edge(tuple(np.diff(e) for e in edges), wet, 0, 1, 1.0)
            u, f = _faces(wet.shape), _faces(wet.shape)
            u[0][1, 1, 0] = 1
            self.assertAlmostEqual(stencil.apply(u, f, False), expected)

    def test_discrete_power_and_incompressible_transport(self):
        flow = Flow(*grid(3, 0.006))
        rng = np.random.default_rng(1943)

        def velocity():
            return tuple((m > 0) * rng.normal(size=m.shape) for m in flow.inverse)

        a, b = velocity(), velocity()
        ka = flow.acceleration(a, False)[0]
        kb = flow.acceleration(b, False)[0]
        self.assertLess(_inner(flow, a, ka), 0)
        self.assertAlmostEqual(_inner(flow, a, kb), _inner(flow, b, ka), places=12)
        # Curl of a compactly supported nodal streamfunction. No boundary
        # transport or normal wall motion. Centred advection is skew here.
        ux, uy, uz = flow.rest
        p = np.zeros((ux.shape[0], uy.shape[1], uz.shape[2] - 1))
        p[1:-1, 1:-1, :2] = rng.normal(size=p[1:-1, 1:-1, :2].shape) * 1e-5
        u = (
            np.diff(p, axis=1) / flow.h[1][None, :, None],
            -np.diff(p, axis=0) / flow.h[0][:, None, None],
            uz,
        )
        self.assertLess(flow.divergence(u), 1e-12)
        f = flow.acceleration(u)[0]
        viscous = flow.acceleration(u, False)[0]
        self.assertAlmostEqual(_inner(flow, u, f), _inner(flow, u, viscous), places=17)

    def test_symmetry_in_z_and_wall_reaction_at_every_stage(self):
        half, wet = grid(3, 0.004)
        full = (*half[:2], np.r_[half[2], 1 - half[2][-2::-1]])
        models = [
            Flow(half, wet),
            Flow(full, np.concatenate([wet, wet[:, :, ::-1]], axis=2)),
        ]
        states = [m.rest for m in models]
        dt = 0.0005
        for step in range(1, 25):
            loads = []
            for k, m in enumerate(models):
                states[k], row = m.step(
                    states[k], dt, inlet((step - 0.5) * dt), inlet(step * dt)
                )
                self.assertLess(row["closure_n"], 1e-10)
                self.assertLess(row["divergence_s_inv"], 1e-9)
                self.assertAlmostEqual(
                    m.momentum(states[k]), inlet(step * dt), places=12
                )
                loads.append(row)
            for key in ("cell_pressure_n", "pressure_n", "shear_n", "momentum_n"):
                self.assertAlmostEqual(loads[0][key], loads[1][key], places=10)
            for half_u, full_u in zip(*states, strict=True):
                np.testing.assert_allclose(
                    half_u, full_u[:, :, : half_u.shape[2]], atol=3e-13
                )

    def test_clock_convergence_and_retained_pressure(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "means.npz"
            result = simulate(4, 4.0, 24, fields=path)
            self.assertGreater(result["hold"]["shear_n"], 0)
            flow = Flow(*grid(4, 0.004))
            with np.load(path, allow_pickle=False) as f:
                for window in ("ramp", "hold"):
                    self.assertAlmostEqual(
                        flow.pressure_force(f[window + "_pa"], True),
                        result[window]["pressure_n"],
                    )
            with self.assertRaises(FileExistsError):
                simulate(4, 4.0, 24, fields=path)
            fine = simulate(4, 4.0, 48)
            finer = simulate(4, 4.0, 96)
            for w in ("ramp", "hold"):
                x, y, z = [v[w]["momentum_n"] for v in (result, fine, finer)]
                self.assertLess(abs(y - z), 0.4 * abs(x - y))
