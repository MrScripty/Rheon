"""Physics and indexing checks for the independent counterflow matrix."""
import unittest

import numpy as np

import periodic_shear_modes as ring
import slab_counterflow as flow


class CounterflowTests(unittest.TestCase):
    def test_uniform_flow_recovers_periodic_ring_for_every_profile(self):
        n = 16
        index, spans = flow.mesh(n)
        self.assertEqual(np.sum(spans**2), n*n)
        # Lift each ring basis vector to a field constant in Y.
        lift = np.zeros((len(spans), len(ring.line(n))))
        for ids in index:
            lift[ids, np.arange(len(ids))] = spans[ids]/np.sqrt(n*ring.line(n))
        np.testing.assert_allclose(lift.T @ lift, np.eye(lift.shape[1]), atol=1e-14)
        for method in ring.METHODS:
            actual = flow.generator(np.ones(n), method) @ lift
            np.testing.assert_allclose(actual, lift @ ring.generator(n, method), atol=1e-14)

    def test_counterflow_exact_fine_ramp_and_energy(self):
        # Match the Rust 8/16 slab with u=y-27/64, w=x/2+y/4.
        n = 16
        index, spans = flow.mesh(n)
        y = (np.arange(n)+.5)/n
        a = flow.generator(y - 27/64, "cycle")
        widths = ring.line(n)
        x = (np.cumsum(widths) - widths/2)/n
        initial = np.empty(len(spans))
        for j, ids in enumerate(index):
            centre = (j//widths + .5)*widths/n
            initial[ids] = .5*x + .25*centre
        rate = n*(a @ (initial*spans))/spans
        for j in range(2,14):
            actual = rate[index[j, 2:10]]
            np.testing.assert_allclose(actual, -.5*(y[j]-27/64), atol=1e-14, rtol=0)
        np.testing.assert_allclose(a.T, -a, atol=1e-15)
        np.testing.assert_allclose(a @ spans, 0., atol=1e-15)
        np.testing.assert_allclose(spans @ a, 0., atol=1e-15)

    def test_opposing_rates_do_not_cancel_the_exchange(self):
        for case in ("smooth", "alternating"):
            speeds = flow.speeds(16, case)
            self.assertLess(speeds[0]*speeds[1], 0.)
            for method in ring.METHODS:
                row = flow.measure(16, case, method)
                if method == "affine":
                    self.assertGreater(row["gain"], 1.)
                else:
                    self.assertAlmostEqual(row["gain"], 1., places=12)
                    self.assertLess(row["scaled_row_bound"], np.sqrt(3.))
