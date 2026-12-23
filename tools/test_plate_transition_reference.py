"""Continuum identities and independent quadrature for the smooth plate ramp."""

import math
import unittest

from plate_transition_reference import cell_average_m_s, cumulative_impulse_pa_s, shear_pa


def simpson(f, panels):
    """Composite Simpson rule on [0,1] for an even panel count."""
    interior = math.fsum((4 if i % 2 else 2)*f(i/panels) for i in range(1, panels))
    return (f(0.) + interior + f(1.))/(3*panels)


def direct_average(t, lo, hi):
    """Sample the pointwise start solution in space and actual release time."""
    stop = min(t, .006)

    def integrand(f):
        released = f*stop
        s = released/.006
        acceleration = .1*6*s*(1-s)/.006
        if released == t:
            # At zero age the unit increment reaches all y>0.
            return acceleration
        length = 2*math.sqrt(.001*(t-released))
        return acceleration*simpson(lambda y: math.erf((lo+y*(hi-lo))/length), 256)

    return stop*simpson(integrand, 1024)


class PlateTests(unittest.TestCase):
    def test_closed_form_targets_in_coupled_plate_benchmark(self):
        scale = .1*math.sqrt(.001/(math.pi*.006))
        self.assertAlmostEqual(shear_pa(.006), scale*8/5, delta=2e-16)
        self.assertAlmostEqual(shear_pa(.012), scale*12*(6-4*math.sqrt(2))/5, delta=2e-16)
        ramp = cumulative_impulse_pa_s(.006)
        hold = cumulative_impulse_pa_s(.012) - ramp
        self.assertAlmostEqual(ramp, .006*scale*48/35, delta=2e-18)
        self.assertAlmostEqual(hold, .006*scale*64*(2-math.sqrt(2))/35, delta=2e-18)

    def test_zero_age_small_times_and_continuity_at_end_of_ramp(self):
        for f in (shear_pa, cumulative_impulse_pa_s,
                  lambda t: cell_average_m_s(t, 0., 1/256)):
            self.assertEqual(f(0.), 0.)
            for side in (0., math.inf):
                self.assertAlmostEqual(f(math.nextafter(.006, side)), f(.006), delta=1e-16)
        # U starts quadratically. The leading impulse grows as t^(5/2).
        t = 6.e-15
        self.assertTrue(math.isclose(shear_pa(4*t)/shear_pa(t), 8., rel_tol=1e-11))
        ratio = cumulative_impulse_pa_s(t)/(t*shear_pa(t))
        self.assertTrue(math.isclose(ratio, .4, rel_tol=1e-11))

    def test_velocity_against_spatial_and_temporal_point_quadrature(self):
        # A cell starting at zero is sampled only during hold so the
        # direct time rule has no unresolved near-wall endpoint.
        for t, lo, hi in [(.002, .0018, .0028), (.006, .0008, .0025),
                          (.009, 0., .002), (.012, .003, .007),
                          (.004, .002, math.nextafter(.002, math.inf))]:
            with self.subTest(t=t, lo=lo):
                self.assertAlmostEqual(cell_average_m_s(t, lo, hi), direct_average(t, lo, hi),
                                       delta=5e-13)

    def test_outer_speed_and_momentum_deficit_over_nonuniform_cells(self):
        # Above 0.1 m the complementary error function is negligible
        # even for the oldest contribution. Integrate rho*(U-u) dy.
        edges = (0., .00001, .0006, .003, .0078125, .1)
        for t in (.0002, .003, .006, .00601, .009, .012):
            s = min(t/.006, 1.)
            outer = .1*s*s*(3-2*s)
            self.assertEqual(cell_average_m_s(t, .1, .2), outer)
            cells = [(b-a, cell_average_m_s(t, a, b)) for a, b in zip(edges, edges[1:])]
            deficit = math.fsum(width*(outer-u) for width, u in cells)
            self.assertAlmostEqual(deficit, cumulative_impulse_pa_s(t), delta=2e-17)
            self.assertTrue(all(0. < u <= outer for _, u in cells))

    def test_wall_gradient_and_time_derivative_of_impulse_both_recover_shear(self):
        for t in (.0005, .003, .0059, .0061, .009, .012):
            # The wall is at rest. The mean of a linear profile on [0,h]
            # is h/2 times its slope. Cancel the leading curvature error.
            h = 1e-8
            coarse = .002*cell_average_m_s(t, 0., h)/h
            fine = .004*cell_average_m_s(t, 0., h/2)/h
            self.assertAlmostEqual(2*fine-coarse, shear_pa(t), delta=3e-13)
            dt = 1e-8
            change = cumulative_impulse_pa_s(t+dt) - cumulative_impulse_pa_s(t-dt)
            self.assertAlmostEqual(change/(2*dt), shear_pa(t), delta=2e-11)

    def test_invalid_times_and_cell_extents(self):
        for t in (-.001, math.nan, math.inf):
            for f in (shear_pa, cumulative_impulse_pa_s,
                      lambda x: cell_average_m_s(x, 0., .1)):
                with self.assertRaisesRegex(ValueError, "time"):
                    f(t)
        for lo, hi in [(-.01, .02), (.01, .01), (.01, .005), (0., math.inf), (math.nan, .5)]:
            with self.assertRaisesRegex(ValueError, "cell bounds"):
                cell_average_m_s(0., lo, hi)


if __name__ == "__main__":
    unittest.main()
