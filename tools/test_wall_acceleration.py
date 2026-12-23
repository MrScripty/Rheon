"""Check the independent one-dimensional acceleration comparison."""
import math
import unittest

from wall_acceleration import END, GRIDS, HEIGHT, MU, RHO, advance, partition, reference, stages


class AccelerationTest(unittest.TestCase):
    def test_far_boundary_is_negligible_for_the_short_transient(self):
        impulse, end = reference()
        half_space = 2 * math.sqrt(MU*RHO*END/math.pi)
        self.assertAlmostEqual(end/half_space, 1., places=13)
        self.assertAlmostEqual(impulse/(half_space*END*2/3), 1., places=11)

    def test_two_real_stage_equations_for_a_nonuniform_initial_profile(self):
        for n in GRIDS:
            widths, count = partition(n)
            self.assertAlmostEqual(math.fsum(widths), HEIGHT)
            self.assertAlmostEqual(math.fsum(widths[:count]), 4/n)
            self.assertAlmostEqual(math.fsum(widths[:n//2]), 1/64)
            cells = widths[:count]
            mass = [RHO*w for w in cells]
            links = [2*MU/(a+b) for a, b in zip([0.] + cells, cells)]
            old = [math.sin(i/3) for i in range(count)]
            dt = END/48
            acceleration = -3.5
            v, w = stages(mass, links, old, dt, acceleration)

            def rates(u):
                flux = [k*(b-a) for k, a, b in zip(links, [0.] + u, u)] + [0.]
                return [acceleration + (b-a)/m for a, b, m in zip(flux, flux[1:], mass)]

            for a, b, y, y1, y2 in zip(rates(v), rates(w), old, v, w):
                self.assertAlmostEqual(y1, y + dt*(5*a-b)/12, places=12)
                self.assertAlmostEqual(y2, y + dt*(3*a+b)/4, places=12)

    def test_both_schedules_balance_work_and_impulse(self):
        for steps in (48, 96, 192):
            for n in GRIDS:
                split, forced = [advance(n, steps, method) for method in (False, True)]
                for row in (split, forced):
                    self.assertLess(row["momentum_error_pa_s"], 1e-14)
                    self.assertLess(row["energy_error_j_m2"], 1e-16)
                    self.assertGreaterEqual(row["damping_j_m2"], 0.)
                self.assertLess(abs(forced["impulse_rel"]), abs(split["impulse_rel"]))
                if n >= 96:
                    self.assertLess(abs(forced["end_rel"]), 0.005)
                    self.assertGreater(abs(split["end_rel"]), 0.2)


if __name__ == "__main__":
    unittest.main()
