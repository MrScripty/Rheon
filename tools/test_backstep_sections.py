"""Analytical flow, quadrature and coverage checks for wake sections."""

from dataclasses import replace
import math
import unittest

from backstep_cfl3d import Cfl3d
from backstep_reference import Friction, Pressure, ProfilePoint, Reference
import backstep_sections as sections
from backstep_wake import HEIGHTS, STATIONS, Wake


def example():
    # U=(x−5)(y−0.3), V=0.3y−y²/2 + constant(x). A station-dependent
    # offset in V cancels in a slab and need not be extrapolated to y=0.
    points = {
        x: tuple(
            ProfilePoint(
                y,
                (x - 5) * (y - 0.3),
                0.3 * y - y * y / 2 + x * x / 100,
                x * y / 1000,
                0.1,
                -(x - 3) * y / 1000,
                0,
                0,
                0,
                0,
            )
            for y in HEIGHTS
        )
        for x in STATIONS
    }
    return Wake(
        Reference(
            tuple(Friction(x, (x - 4) / 1000, 0) for x in STATIONS),
            tuple(Pressure(x, x / 100, 0) for x in STATIONS),
            (),
            {},
        ),
        points,
    )


class SectionTests(unittest.TestCase):
    def test_velocity_integrals_resolve_reversal_and_internal_knots(self):
        # U=-1 to +1 on the first half of the slab, +1 on the second.
        u = [(0, -3), (0.5, 1), (1, 1)]
        mass, momentum = sections.velocity_integrals(iter(u), 0.25, 0.75)
        self.assertAlmostEqual(mass, 0.25)
        self.assertAlmostEqual(momentum, 1 / 3)
        self.assertEqual(sections.velocity_integrals(u, 0.3, 0.3), (0.0, 0.0))
        for lo, hi in [(-0.1, 1), (0, 1.1), (0.3, 0.2), (math.nan, 0.5)]:
            with self.assertRaisesRegex(
                ValueError, "^Velocity integral outside profile or reversed$"
            ):
                sections.velocity_integrals(u, lo, hi)
        for bad in [[(0, 0), (0, 0), (1, 1)], [(0, 0), (0.5, math.nan), (1, 1)]]:
            with self.assertRaisesRegex(
                ValueError, "^Expected finite ordered samples$"
            ):
                sections.velocity_integrals(bad, 0.1, 0.9)

    def test_all_measured_slabs_and_signs(self):
        rows = sections.sections(example())
        self.assertEqual(len(rows), 220)
        self.assertEqual(len({(r["x0"], r["x1"], r["y0"], r["y1"]) for r in rows}), 220)
        for r in rows:
            a, b, low, high = (r[k] for k in ("x0", "x1", "y0", "y1"))
            delta = 0.3 * (high - low) - (high**2 - low**2) / 2
            self.assertAlmostEqual(r["observed_delta_v_m_s"], delta)
            self.assertAlmostEqual(r["observed_delta_v_from_u_m_s"], delta)
            self.assertAlmostEqual(r["observed_v_slab_error"], 0)
            axial = (10 - a - b) * ((high - 0.3) ** 3 - (low - 0.3) ** 3) / 3
            self.assertAlmostEqual(r["observed_axial_slab_pa"], axial)
            self.assertAlmostEqual(r["observed_uu_slab_pa"], -(high**2 - low**2) / 2000)
            self.assertAlmostEqual(
                r["observed_floor_pressure_slab_pa"], -(high - low) / 200
            )
            self.assertAlmostEqual(
                r["observed_station_shear_change_pa"], (b - a) * high / 1000
            )
            self.assertAlmostEqual(
                r["observed_base_modeled_pa"], ((a + b) / 2 - 3) * low / 1000
            )
            self.assertAlmostEqual(
                r["observed_modeled_pa"], ((a + b) / 2 - 3) * high / 1000
            )
            self.assertIsNone(r["cfl3d_delta_v_from_u_m_s"])
            self.assertIsNone(r["cfl3d_floor_pressure_slab_pa"])

    def test_interior_v_bias_affects_nearby_reaches_and_x_weighting(self):
        wake = example()
        wake.profiles[5] = tuple(
            replace(p, v=p.v + 0.04) if p.y == 0.5 else p for p in wake.profiles[5]
        )
        rows = {
            (r["x0"], r["x1"]): r
            for r in sections.sections(wake)
            if r["y0"] == 0.1 and r["y1"] == 0.5
        }
        self.assertEqual(set(rows), {(4, 5), (5, 5.5), (5.5, 6), (4, 6)})
        for reach, bias in [
            ((4, 5), 0.02),
            ((5, 5.5), 0.02),
            ((5.5, 6), 0),
            ((4, 6), 0.015),
        ]:
            self.assertAlmostEqual(rows[reach]["observed_v_slab_error"], bias)
        self.assertAlmostEqual(rows[4, 6]["endpoint_delta_v_m_s"], 0)
        self.assertAlmostEqual(rows[4, 6]["rounding_bound_m_s"], 0.0012)
        self.assertAlmostEqual(rows[5, 5.5]["rounding_bound_m_s"], 0.0018)

    def test_axial_and_transfer_additivity_over_unequal_reaches(self):
        rows = [
            r for r in sections.sections(example()) if r["y0"] == 0.2 and r["y1"] == 0.6
        ]
        for field in (
            "observed_delta_v_m_s",
            "observed_delta_v_from_u_m_s",
            "observed_axial_slab_pa",
            "observed_uu_slab_pa",
            "observed_advection_pa",
            "observed_base_advection_pa",
            "observed_floor_pressure_slab_pa",
        ):
            summed = sum((r["x1"] - r["x0"]) * r[field] for r in rows[:-1])
            self.assertAlmostEqual(summed, 2 * rows[-1][field])
        # U_left = -0.3, V_left = 0.16, U_right = 0 on 4→5.
        self.assertAlmostEqual(rows[0]["observed_advection_pa"], 0.024)

    def test_mesh_levels_and_legacy_aggregate(self):
        wake = example()
        for y in [0.07, 0.1, 0.145, 0.5, 1]:
            old = wake.mean(4, 6, y)
            current = sections.mean(wake, 4, 6, y)
            for key, value in old.items():
                if value is None:
                    self.assertIsNone(current[key])
                else:
                    self.assertAlmostEqual(current[key], value)
        r = sections.mean(wake, 5, 5.5, 0.05)
        self.assertIsNone(r["observed_axial_slab_pa"])
        self.assertIsNone(r["observed_delta_v_from_u_m_s"])
        self.assertAlmostEqual(r["observed_wall_pa"], -1.25 / 2000)
        self.assertAlmostEqual(r["observed_floor_pressure_pa"], -0.05 / 200)
        r = sections.mean(wake, 5, 5.5, 0.25)
        self.assertAlmostEqual(r["observed_delta_v_from_u_m_s"], 0.15 * (0.3 - 0.175))
        for args in [
            (4, 4, 0.5),
            (4, 5.5, 0.5),
            (6, 10, 0.5),
            (4, 5, 0),
            (4, 5, 1.1),
            (4, 5, math.nan),
        ]:
            with self.assertRaisesRegex(
                ValueError, "^Outside the measured wake sections$"
            ):
                sections.mean(wake, *args)

    def test_independent_profile_resampling_uses_only_observed_stations(self):
        # A triangular pulse between two measured heights vanishes on
        # resampling. The native profile still transports its full area.
        zero = ((0, 0), (1, 0))
        cfd = Cfl3d(
            (),
            # Cp=x/8 plus a gauge offset. The interior stations must
            # interpolate on this side of the step.
            ((0, 1), (0, -1), (4, -0.5), (6, -0.25)),
            {4: zero, 6: ((0, 0), (0.2, 0), (0.25, 1), (0.3, 0), (1, 0))},
            {4: ((0, 0), (1, -0.014)), 6: ((0, 0), (1, -0.016))},
        )
        rows = sections.sections(example(), cfd)
        for r in rows:
            self.assertAlmostEqual(
                r["cfl3d_floor_pressure_slab_pa"], -(r["y1"] - r["y0"]) / 16
            )
            if (r["x0"], r["x1"]) != (4, 6):
                self.assertIsNone(r["cfl3d_delta_v_from_u_m_s"])
        row = next(
            r
            for r in rows
            if r["x0"] == 4 and r["x1"] == 6 and r["y0"] == 0.1 and r["y1"] == 0.5
        )
        self.assertAlmostEqual(row["cfl3d_delta_v_from_u_m_s"], -0.025)
        self.assertAlmostEqual(row["cfl3d_delta_v_sparse_m_s"], 0)
        self.assertAlmostEqual(row["cfl3d_axial_slab_pa"], -1 / 60)
        # More negative covariance downstream raises downward shear,
        # from 7 to 8 mPa at half height.
        self.assertAlmostEqual(row["cfl3d_station_shear_change_pa"], 0.001)


if __name__ == "__main__":
    unittest.main()
