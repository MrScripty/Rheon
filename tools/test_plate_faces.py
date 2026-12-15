"""Manufactured span-mean fields for the developing-plate face diagnostic."""

from itertools import pairwise
import unittest

from plate_compare import Cell
from plate_faces import faces


SAMPLE = dict(
    case="example",
    step=9,
    time=0.5,
    nx=4,
    ny=4,
    length=1,
    height=0.5,
    re_l=64,
    div_max=0.0,
)


def field(wall):
    # Only the first row's U varies in x. Continuity requires one fixed V
    # above that row in each column, with dy / dx = 1/2.
    layers = [{"u": u} for u in (wall[0], 1, 1, 1)]
    columns = []
    for a, b in pairwise(wall):
        v = (a - b) / 2
        columns.append([Cell((a + b) / 2, v / 2, 0, 1, 0)] + [Cell(1, v, 0, 1, 0)] * 3)
    return layers, columns


class FacesTests(unittest.TestCase):
    def test_reversal_and_wall_force_include_endpoint_half_cells(self):
        wall = [0.5, 0.25, 0.375, 0.125, -0.125]
        layers, columns = field(wall)
        result = faces(layers, SAMPLE, columns)
        self.assertEqual([r["u_first"] for r in result], wall)
        self.assertEqual(
            [r["v_top"] for r in result], [None, 0.125, -0.0625, 0.125, 0.125]
        )
        self.assertIsNone(result[0]["x_mid"])
        self.assertIsNone(result[1]["outlet_backflow_m3_s"])
        last = result[-1]
        self.assertEqual(last["x"], 1)
        self.assertEqual(last["x_mid"], 0.875)
        self.assertEqual(last["cf"], -0.0625)
        self.assertEqual(last["re_theta"], -1.125)
        self.assertEqual(last["endpoint_mean_cf"], 0.1171875)
        self.assertAlmostEqual(last["endpoint_wall_force_n"], -0.00234375)
        self.assertAlmostEqual(last["outlet_backflow_m3_s"], 0.000625)
        self.assertAlmostEqual(last["flow_m3_s"], 0.014375)
        self.assertAlmostEqual(last["flow_residual_m3_s"], 0)
        self.assertEqual(last["div_max"], 0)

    def test_alternating_faces_hidden_by_constant_column_means(self):
        wall = [0.75, 0.25, 0.75, 0.25, 0.75]
        layers, columns = field(wall)
        self.assertTrue(all(c[0].u == 0.5 for c in columns))
        result = faces(layers, SAMPLE, columns)
        self.assertEqual([r["u_first"] for r in result], wall)
        self.assertEqual(result[-1]["outlet_backflow_m3_s"], 0)

    def test_zero_net_flow_error_does_not_hide_local_divergence(self):
        layers, columns = field([1] * 5)
        for c, v in zip(columns, (0.01, -0.01)):
            c[1] = c[1]._replace(v=v)
        with self.assertRaisesRegex(ValueError, "divergence"):
            faces(layers, SAMPLE, columns)

    def test_wrong_dimensions(self):
        layers, columns = field([1] * 5)
        with self.assertRaises(ValueError):
            faces(layers, SAMPLE, columns[:-1])
