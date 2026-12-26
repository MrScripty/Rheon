import unittest

import numpy as np

from floating_box import Box

WATER = 998.2


def respond(box, free=(True, True, True)):
    mass = WATER * 2 * box.half * box.draft
    return box.respond(WATER, mass, 0.3775, free)


class FloatingBox(unittest.TestCase):
    def test_waves_keep_their_energy(self):
        box = Box(1.2, 0.4, 0.3, 0.1)
        for free in ((True,) * 3, (False,) * 3, (False, True, False)):
            _, back, on, _ = respond(box, free)
            self.assertAlmostEqual(abs(back) ** 2 + abs(on) ** 2, 1, delta=1e-5)

    def test_added_mass_and_damping_are_symmetric(self):
        # The surge force of a turning box is the moment of a moving box.
        _, _, _, added = respond(Box(1.2, 0.4, 0.3, 0.1))
        self.assertLess(abs(added - added.T).max(), 1e-5 * abs(added).max())

    def test_long_waves_carry_the_box_with_the_surface(self):
        box = Box(12, 0.4, 0.3, 0.1)
        surge, heave, pitch = np.abs(respond(box)[0])
        self.assertAlmostEqual(heave, 1, delta=0.01)
        self.assertAlmostEqual(pitch / box.k, 1, delta=0.02)
        self.assertAlmostEqual(surge * np.tanh(box.k * box.depth), 1, delta=0.01)

    def test_more_modes_change_little(self):
        coarse, fine = (np.abs(respond(Box(1.2, 0.4, 0.3, 0.1, modes=m))[0]) for m in (30, 60))
        self.assertLess(abs(coarse / fine - 1).max(), 0.005)

    def test_a_wall_in_front_returns_the_waves(self):
        box = Box(1.2, 0.4, 0.3, 0.1)
        # Nothing returned, nothing changed. Half a wave further is the same.
        self.assertEqual(box.between(0, 2), 1)
        again = box.between(0.2, 2 + np.pi / box.k)
        self.assertAlmostEqual(abs(again - box.between(0.2, 2)), 0, delta=1e-12)


if __name__ == "__main__":
    unittest.main()
