"""Analytic panel loads and comparison with the fitted flow's force totals."""

import math
import unittest

import numpy as np

from bracket_fitted_flow import Flow
from bracket_fitted_reference import grid, inlet
from bracket_fitted_regions import summarize
from bracket_inertia import fitted_grid


def _empty(fluid):
    nx, ny, nz = fluid.shape
    return np.zeros((nx + 1, ny, nz)), np.zeros(fluid.shape)


class FittedRegionTests(unittest.TestCase):
    def test_bands_have_fixed_area_on_different_graded_grids(self):
        w = 1 / 32
        # One concave line has two side strips and three squares on each
        # cap. Each of the ten convex vertices has three incident squares.
        notch = 2 * 0.44 * w + 6 * w**2
        vertices = 30 * w**2
        interior = (4 * 0.58 - 12 * w) * (0.44 - 2 * w)
        interior += 2 * ((0.58 - 2 * w) ** 2 - 0.37**2)
        for count, first in ((3, 0.015), (7, 0.001)):
            with self.subTest(count=count):
                edges, fluid = grid(count, first)
                groups = summarize(edges, fluid, *_empty(fluid))
                area = {k: v["area_m2"] for k, v in groups["by_region"].items()}
                self.assertAlmostEqual(area["interior"], interior, places=14)
                self.assertAlmostEqual(area["convex_vertex"], vertices, places=14)
                self.assertAlmostEqual(area["reentrant_edge"], notch, places=14)
                self.assertAlmostEqual(
                    area["convex_edge"], 1.4198 - notch - vertices - interior, places=14
                )
                parts = groups["by_face_region"]
                for name in ("+X 0.42", "+Y 0.42"):
                    self.assertAlmostEqual(
                        parts[name]["reentrant_edge"]["area_m2"], 0.44 * w, places=14
                    )
                for name in ("−Z 0.28", "+Z 0.72"):
                    self.assertAlmostEqual(
                        parts[name]["reentrant_edge"]["area_m2"], 3 * w**2, places=14
                    )

    def test_linear_pressure_extrapolates_to_each_x_wall(self):
        edges, fluid = grid(4, 0.005)
        ux, p = _empty(fluid)
        x = (edges[0][:-1] + edges[0][1:]) / 2
        p[:] = (2 - 3 * x)[:, None, None]
        faces = summarize(edges, fluid, ux, p)["by_face"]
        for name, wall, sign, length in (
            ("−X 0.21", 0.21, -1, 0.58),
            ("+X 0.42", 0.42, 1, 0.37),
            ("+X 0.79", 0.79, 1, 0.21),
        ):
            area = length * 0.44
            load = faces[name]
            self.assertAlmostEqual(load["area_m2"], area, places=14)
            self.assertAlmostEqual(
                load["pressure_n"], -sign * (2 - 3 * wall) * area, places=14
            )
            centre = wall + sign * 0.0025
            self.assertAlmostEqual(
                load["cell_pressure_n"], -sign * (2 - 3 * centre) * area, places=14
            )
            self.assertEqual(load["shear_n"], 0)
        # A pressure gradient of -3 Pa/m exerts 3 N per m³ of solid.
        self.assertAlmostEqual(
            math.fsum(g["drag_n"] for g in faces.values()), 3 * 0.1995 * 0.44, places=14
        )

    def test_y_shear_uses_wet_width_on_each_side_of_the_bracket(self):
        edges, fluid = fitted_grid(1)
        ux, p = _empty(fluid)
        # This coarse fixture has just one panel across each arm and a
        # different first wet width inside the notch. Load only the Y walls.
        ux[:, :, -1] = 0.4
        faces = summarize(edges, fluid, ux, p)["by_face"]
        for name, wet_width, length in (
            ("−Y 0.21", 0.21, 0.58),
            ("+Y 0.42", 0.37, 0.37),
            ("+Y 0.79", 0.21, 0.21),
        ):
            stress = 0.001 * 0.4 / (wet_width / 2)
            self.assertAlmostEqual(
                faces[name]["shear_n"], stress * length * 0.44, places=16
            )
        self.assertEqual(faces["−Z 0.28"]["shear_n"], 0)
        self.assertEqual(faces["+Z 0.72"]["shear_n"], 0)

    def test_one_staggered_sample_splits_between_panels_on_both_caps(self):
        edges, fluid = grid(3, 0.015)
        ux, p = _empty(fluid)
        # The chosen X face lies in a wet row below the cap. It abuts the
        # first two panels along X, with Y in the low edge band. The second
        # panel straddles the end of the vertex square.
        x, y, z = (a.tolist() for a in edges)
        i = x.index(0.21) + 1
        ux[i, y.index(0.21), z.index(0.28) - 1] = -0.75
        self.assertGreater(x[i + 1], 0.21 + 1 / 32)
        groups = summarize(edges, fluid, ux, p)
        caps = groups["by_face_region"]
        self.assertEqual(caps["+Z 0.72"], caps["−Z 0.28"])
        # The tangent velocity averages to -0.375 m/s at 7.5 mm from the wall.
        trace = 0.001 * -0.375 / 0.0075
        vertex = trace * 0.015 / 32
        combined = trace * 0.015 * (x[i + 1] - 0.21)
        for name in ("−Z 0.28", "+Z 0.72"):
            self.assertAlmostEqual(
                caps[name]["convex_vertex"]["shear_n"], vertex, places=16
            )
            self.assertAlmostEqual(
                caps[name]["convex_edge"]["shear_n"], combined - vertex, places=16
            )
            self.assertAlmostEqual(
                groups["by_face"][name]["drag_n"], combined, places=16
            )

    def test_mean_stage_loads_match_time_resolved_flow(self):
        edges, fluid = grid(3, 0.006)
        flow = Flow(edges, fluid)
        state, dt = flow.rest, 0.0005
        samples, rows = [], []
        for i in range(3):
            state, row = flow.step(
                state,
                dt,
                inlet((i + 0.5) * dt),
                inlet((i + 1) * dt),
                observe=lambda ux, p: samples.append((ux, p)),
            )
            rows.append(row)
        ux, p = (np.mean(fields, axis=0) for fields in zip(*samples, strict=True))
        groups = summarize(edges, fluid, ux, p)
        for name in ("pressure_n", "cell_pressure_n", "shear_n", "drag_n"):
            expected = math.fsum(row[name] for row in rows) / len(rows)
            for key in ("by_face", "by_region"):
                self.assertAlmostEqual(
                    math.fsum(v[name] for v in groups[key].values()),
                    expected,
                    places=13,
                )

    def test_reject_inconsistent_geometry_or_fields(self):
        edges, fluid = grid(3, 0.005)
        ux, p = _empty(fluid)
        with self.assertRaisesRegex(ValueError, "finite ux with shape"):
            summarize(edges, fluid, ux[:-1], p)
        with self.assertRaisesRegex(ValueError, "finite p with shape"):
            summarize(edges, fluid, ux, np.full_like(p, np.nan))
        with self.assertRaisesRegex(ValueError, "Fluid mask"):
            summarize(edges, np.ones_like(fluid), ux, p)
        x, y, z = edges
        with self.assertRaisesRegex(ValueError, "lower half"):
            summarize((x, y, z * 2), fluid, ux, p)
        shifted = x.copy()
        shifted[x == 0.42] += 0.0001
        with self.assertRaisesRegex(ValueError, "every bracket plane"):
            summarize((shifted, y, z), fluid, ux, p)
