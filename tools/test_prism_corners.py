"""A corner study must reject load records belonging to a different field."""

import unittest
from unittest.mock import patch


import prism_corners
from test_prism_corner_pressure import _fixture
from test_prism_corner_work import fixture


class CornerHistoryTests(unittest.TestCase):
    def test_pressure_columns_bind_saved_means_to_recorded_loads(self):
        run, field, data, probe = _fixture(0.25)
        _, _, _, _, u, v, _, _, _, wet = fixture(64, 0.25)
        data.update(wet=wet, hold_u=u, hold_v=v)

        def measured(driver, run, samples):
            p = probe(driver, run, samples)
            p[:, 10] = 2 * p[:, 8]
            p[:, 11:] = 0.125
            return p

        force = measured(None, run, data["hold_pa"])[:, 8].sum()
        row = dict(
            applied_pressure_n=2 * force,
            normal_n=0.001,
            shear_n=0.02,
            constrained_shear_n=0.0,
            dual_blocked_n=0.0,
            **{f"p{i}_n": force / 8 for i in range(8)},
        )
        with patch.object(prism_corners.prism_pressure, "_probe", measured):
            result = prism_corners._window(None, run, field, data, [row])
            self.assertAlmostEqual(result["loads"]["all"]["solver_n"], force)
            self.assertEqual(result["interval_means_n"]["normal_n"], 0.001)
            self.assertGreater(result["flux"]["x_multi"]["count"], 0)
            self.assertGreater(
                result["mean_velocity_proxies"]["triangle_all"]["count"], 0
            )
            for mismatch in [
                {"p1_n": 0.1, "p3_n": force / 4 - 0.1},
                {"applied_pressure_n": force},
            ]:
                with self.assertRaises(ValueError):
                    prism_corners._window(None, run, field, data, [row | mismatch])
