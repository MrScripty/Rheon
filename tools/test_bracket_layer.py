"""Analytical, Rust plate and bracket geometry checks for the layer control."""

import csv
import io
import math
import unittest

from bracket_layer import MU, RAMP, RHO, SPEED, Column, exact_impulse, schedule, study
from bracket_layer_resolution import sweep


class PlateTests(unittest.TestCase):
    def test_impulse_from_superposed_stokes_starts(self):
        scale = MU*SPEED * math.sqrt(RAMP*RHO/(math.pi*MU))
        self.assertEqual(exact_impulse(0.), 0.)
        self.assertAlmostEqual(exact_impulse(RAMP), 48/35 * scale, delta=1e-17)
        # Simpson quadrature of the smooth hold integrand, independent of
        # the primitive and the equal timestep schedule in the control.
        n = 1024
        def integrand(q):
            return q*(1-q)*math.sqrt(2-q)

        integral = math.fsum((4 if i % 2 else 2) * integrand(i/n) for i in range(1, n)) / (3*n)
        self.assertAlmostEqual(exact_impulse(2*RAMP), 12*scale*integral, delta=1e-15)

    def test_matches_rust_impulsive_plate_column_balance(self):
        # Reproduce the 16³ unit-area reference with
        # cargo test --no-default-features --lib impulsive_plate_column_balance -- --nocapture
        # Rust prints relative impulse and endpoint errors to nine significant figures.
        references = [
            ("full-cell", 0., -6.90422463e-1, -4.05016855e-1),
            ("full-cell", 1/64, -8.94049971e-1, -7.90857696e-1),
            ("full-cell", 1/2, -8.43342432e-1, -6.92761061e-1),
            ("full-cell", 7/8, -7.51144371e-1, -5.17803962e-1),
            ("planar", 0., -5.94138774e-1, -2.41750541e-1),
            ("planar", 1/64, -5.89168606e-1, -2.32196475e-1),
            ("planar", 1/2, -4.67909409e-1, -8.30337372e-3),
            ("planar", 7/8, -6.21697670e-1, -2.87304672e-1),
        ]
        end = .0125
        exact = .02/math.sqrt(math.pi*.01*end)
        for method, shift, impulse_error, shear_error in references:
            with self.subTest(method=method, shift=shift):
                col = Column(16, 1-shift, method, rho=2., mu=.02, initial=1.)
                impulse = sum(end/4*col.step(end/4)[0] for _ in range(4))
                self.assertAlmostEqual(impulse/(2*end*exact)-1, impulse_error, delta=5e-10)
                self.assertAlmostEqual(col.traction()/exact-1, shear_error, delta=5e-10)

    def test_planar_stress_on_a_quadratic_profile(self):
        for wet in (.16, .24, .5, .68, .84, .88, 1.):
            col = Column(128, wet, "planar")
            for i in range(len(col.velocity)):
                y = max(0., wet-.5+i)/128
                col.velocity[i] = 5*y - 300*y*y
            self.assertAlmostEqual(col.traction(), 5*MU, delta=1e-16)

    def test_average_recovers_wall_slope_from_integrated_wet_velocities(self):
        edge = 128
        for wet in (1/1024, .16, .5, .68, .88, 1-1/1024, 1.):
            for slope, curvature in ((-3., 0.), (5., -300.)):
                with self.subTest(wet=wet, slope=slope):
                    col = Column(edge, wet, "average")

                    def primitive(y):
                        return slope*y**2/2 + curvature*y**3/3

                    for i in range(len(col.velocity)):
                        lo, hi = max(0., wet+i-1)/edge, (wet+i)/edge
                        col.velocity[i] = (primitive(hi)-primitive(lo))/(hi-lo)
                    distance = (.5 + wet*(1-wet)/2)/edge
                    self.assertAlmostEqual(col.distance, distance, delta=1e-17)
                    self.assertAlmostEqual(col.traction(), slope*MU, delta=1e-16)
                    shear, wall, _ = col.step(.001)
                    self.assertAlmostEqual(shear, slope*MU, delta=1e-16)
                    if curvature == 0.:
                        self.assertAlmostEqual(wall, MU*distance*slope**2, delta=1e-18)

    def test_average_load_and_wall_work_for_an_isolated_first_layer(self):
        # Unit μ/h. At f=1/2 the blend is 1/2 and the cut correction
        # samples 4/3 with relative stiffness 1/6. At alignment the
        # extrapolation samples 3/2 with relative stiffness 1/2.
        for wet, load, loss in ((.5, 52/45, 118/135), (1., 7/2, 17/4)):
            col = Column(16, wet, "average", mu=1/16)
            col.velocity[0] = 1.
            shear, wall, _ = col.step(.001)
            self.assertAlmostEqual(shear, load, delta=1e-15)
            self.assertAlmostEqual(wall, loss, delta=1e-15)

    def test_average_keeps_the_full_cell_fallback_near_degenerate_cuts(self):
        for wet in (1e-9, 1-1e-9):
            col = Column(96, wet, "average")
            full = Column(96, wet, "full-cell")
            self.assertEqual(col.stencil, "full")
            self.assertEqual(col.distance, full.distance)
            self.assertEqual(col.wall, full.wall)

    def test_ramp_uses_interval_average_for_stress_and_endpoint_for_speed(self):
        col = Column(16, 1., "full-cell")
        ramp, hold = schedule(2)
        first_shear = col.step(*ramp)[0]
        # One step across the entire symmetric ramp sees half the final speed.
        self.assertAlmostEqual(first_shear, MU * (.5*SPEED) / (.5/16))
        self.assertAlmostEqual(col.velocity[0], SPEED - RAMP*first_shear*16/RHO)
        self.assertEqual(hold, (RAMP, 0., 0.))

    def test_explicit_transpose_balances_momentum_and_work(self):
        for method in ("planar", "full-cell", "average"):
            for wet in (.16, .88, 1.):
                col = Column(128, wet, method)
                for dt, mean, end in schedule(12):
                    old = col.velocity.copy()
                    shear, wall, bulk = col.step(dt, mean, end)
                    drag = [m*(u+end-v)/dt for m, u, v in zip(col.mass, old, col.velocity)]
                    self.assertAlmostEqual(math.fsum(drag), shear, delta=1e-13)
                    work = math.fsum((u+mean)*f for u, f in zip(old, drag))
                    self.assertAlmostEqual(work, wall+bulk, delta=1e-14)
                    self.assertGreaterEqual(min(wall, bulk), 0.)
                self.assertAlmostEqual(col.velocity[-1], SPEED, delta=1e-15)


def records(**options):
    return list(csv.DictReader(io.StringIO(study(as_csv=True, **options))))


class BracketTests(unittest.TestCase):
    def test_average_is_opt_in_and_preserves_the_resolution_chart_series(self):
        rows = records(method="average")
        self.assertEqual({r["method"] for r in rows}, {"average"})
        self.assertEqual({r["method"] for r in records()}, {"planar"})
        series = {r["method"] for r in sweep(edges=(96,), clocks=(12,))}
        self.assertEqual(series, {"planar", "full-cell"})

    def test_areas_and_window_differences(self):
        rows = records()
        self.assertEqual(len(rows), 24)
        areas = {"−Y 0.21": .2552, "+Y 0.42": .1628, "+Y 0.79": .0924,
                 "−Z 0.28": .1995, "+Z 0.72": .1995}
        for edge in ("96", "128"):
            for window in ("startup", "hold"):
                group = {r["face"]: r for r in rows if r["edge"] == edge and r["window"] == window}
                total = group.pop("Total")
                self.assertEqual(group.keys(), areas.keys())
                self.assertAlmostEqual(float(total["area_m2"]), .9094)
                for face, area in areas.items():
                    r = group[face]
                    self.assertAlmostEqual(float(r["area_m2"]), area)
                    self.assertAlmostEqual(float(r["viscous_x_n"]), area*float(r["shear_pa"]))
                for field in ("viscous_x_n", "delta_viscous_x_n",
                              "wall_dissipation_w", "bulk_dissipation_w"):
                    combined = sum(float(r[field]) for r in group.values())
                    self.assertAlmostEqual(float(total[field]), combined)
                if edge == "96":
                    self.assertEqual(float(total["delta_viscous_x_n"]), 0.)
        self.assertAlmostEqual(float(rows[-1]["delta_viscous_x_n"]), .00440853703, delta=1e-11)
        full = records(method="full-cell")
        self.assertAlmostEqual(float(full[-1]["delta_viscous_x_n"]), .00048496818, delta=1e-11)

    def test_signed_offsets_and_alignment(self):
        rows = records(edges=[128], offsets=[(0, 0, 0), (.125, 0, 0), (0, .12, 0)])
        for r in rows[12:24]:
            self.assertEqual(float(r["delta_viscous_x_n"]), 0.)
        aligned = {r["face"]: r for r in rows[24:]}
        self.assertEqual(aligned["−Y 0.21"]["stencil"], "extrapolation")
        self.assertEqual(float(aligned["−Y 0.21"]["wet_fraction"]), 1.)
        self.assertAlmostEqual(float(aligned["+Y 0.42"]["wet_fraction"]), .12)
        self.assertEqual(Column(96, 1e-10, "planar").stencil, "full")
        caps = records(edges=[96], offsets=[(0, 0, -.125), (0, 0, .125)])
        self.assertAlmostEqual(float(caps[-1]["delta_viscous_x_n"]), 0., delta=1e-15)

    def test_synthetic_control_holds_wet_fractions_at_both_spacings(self):
        # With the wet fractions fixed, the dimensionless sampling distance
        # must remain identical even if we move the source bracket first.
        rows = records(wet_from_edge=128, offsets=[(0, .12, -.25)])
        for coarse, fine in zip(rows[:12], rows[12:]):
            self.assertEqual(coarse["synthetic_wet_edge"], "128")
            self.assertEqual(coarse["wet_fraction"], fine["wet_fraction"])
            if coarse["face"] != "Total":
                self.assertAlmostEqual(96 * float(coarse["normal_distance_m"]),
                                       128 * float(fine["normal_distance_m"]))
        self.assertEqual(rows[0]["stencil"], "extrapolation")
        self.assertIn("Synthetic control", study(wet_from_edge=96))
        self.assertNotIn("synthetic_wet_edge", records()[0])

    def test_hold_force_matrix_in_millinewtons(self):
        for method, source, coarse, fine in (
                ("planar", 96, 20.97578, 24.91639),
                ("planar", 128, 21.40267, 25.38431),
                ("full-cell", 96, 8.64447, 11.05498),
                ("full-cell", 128, 7.06865, 9.12944)):
            rows = records(method=method, wet_from_edge=source)
            forces = [1000*float(r["viscous_x_n"]) for r in rows
                      if r["face"] == "Total" and r["window"] == "hold"]
            self.assertEqual([round(v, 5) for v in forces], [coarse, fine])

    def test_high_resolution_control_needs_a_source_and_a_stable_clock(self):
        # Only normal spacing changes. The 3D grid stays at its original size.
        rows = records(edges=[128, 256, 2048], wet_from_edge=96, steps=512)
        hold = [r for r in rows if r["window"] == "hold" and r["face"] == "Total"]
        errors = [float(r["shear_pa"])/float(r["exact_shear_pa"])-1 for r in hold]
        self.assertGreater(errors[1], errors[0])
        self.assertLess(abs(errors[-1]), .002)
        with self.assertRaisesRegex(ValueError, "wet-from-edge"):
            study(edges=[2048], steps=512)
        with self.assertRaisesRegex(ValueError, "explicit"):
            study(edges=[2048], wet_from_edge=96, steps=12)
        with self.assertRaises(ValueError):
            study(edges=[2049], wet_from_edge=96, steps=512)

    def test_rejects_unsupported_cases(self):
        for options in (dict(edges=[257]), dict(method="none"), dict(offsets=[(0, 0)]),
                        dict(offsets=[(0, math.nan, 0)]), dict(offsets=[(0, 30, 0)]),
                        dict(steps=0), dict(steps=-2), dict(steps=3), dict(steps=32770),
                        dict(wet_from_edge=0), dict(wet_from_edge=257)):
            with self.subTest(options=options), self.assertRaises(ValueError):
                study(**options)
        with self.assertRaisesRegex(ValueError, "explicit"):
            study(edges=[256], steps=2)
        with self.assertRaisesRegex(ValueError, "two full outer layers"):
            study(edges=[8])


if __name__ == "__main__":
    unittest.main()
