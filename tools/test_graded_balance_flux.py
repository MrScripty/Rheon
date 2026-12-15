"""Independent profile-based checks of the upward volume transported."""

from contextlib import redirect_stderr, redirect_stdout
import io
from pathlib import Path
import tempfile
import unittest

import graded_balance as balance
import graded_balance_flux as flux
from test_graded_balance import write


class FluxTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.meta = [[1, 11, 1, 3, 4, 1.5, 4, 2]]
        inlet = [
            [0, 0, 0.375, 0, 0, 1e-6, 10],
            [1, 0.375, 1, 0, 0, 1e-6, 10],
            [2, 1, 5, 0.25, 0, 0, 10],
            [3, 5, 9, 0.25, 0, 0, 10],
        ]
        write(self.root / "inlet.csv", balance.INLET, inlet)

        self.profiles = []
        for step, second, u in [
            (2, 1, {4: (1, -1), 6: (0.5, 0), 10: (-0.5, 0.5)}),
            (3, 2, {4: (0.5, 0.25), 6: (0.5, -0.5), 10: (1, -0.5)}),
            (5, 3, {}),
        ]:
            for x in (1, 4, 6, 10):
                for j, value in enumerate((*u.get(x, (0, 0)), 0.25, 0.25)):
                    centre = (0.1875, 0.6875, 3, 7)[j]
                    self.profiles.append([step, second, x, j, centre, value, 0])

        # At t=1 the left interval has excess inflow of 3/16 m²/s
        # below the first face and -7/16 m²/s below the second. The
        # following step lasts 1 s, while the next comparison uses 1/8 s.
        self.budgets = []
        self.rows = []
        for step, (time, dt) in enumerate(
            [(0.25, 0.25), (1, 0.75), (2, 1), (2.125, 0.125), (3, 0.875)], 1
        ):
            clock = [step, time, dt]
            self.budgets.append(clock + [1, 0, 0.3, 0.2, 3, 3, 0, 0, 0, 0])
            volumes = {
                3: (0.28125, -0.65625, 0.5625, 0.09375),
                4: (0, 0.087890625, -0.03515625, -0.03515625),
            }.get(step, (0, 0, 0, 0))
            for i, volume in enumerate(volumes):
                x0, x1 = (4, 6) if i < 2 else (6, 10)
                j, y = (1, 0.375) if i % 2 == 0 else (2, 1)
                self.rows.append(clock + [x0, x1, j, y] + [0] * 13 + [volume, 0])

    def save(self):
        write(self.root / "metadata.csv", balance.METADATA, self.meta)
        write(self.root / "profiles.csv", flux.PROFILES, self.profiles)
        write(self.root / "budgets.csv", balance.BUDGETS, self.budgets)
        write(self.root / "balance.csv", balance.BALANCE, self.rows)

    def test_signed_flux_follows_each_snapshot_even_at_adjacent_seconds(self):
        self.save()
        self.assertEqual(flux.check_flux(self.root), (8, 0.0))
        output = io.StringIO()
        with redirect_stdout(output):
            flux.main([str(self.root)])
        self.assertEqual(output.getvalue(), "count,max_abs_error_m_s\n8,0.0\n")

    def test_separate_integrals_to_each_height(self):
        self.profiles[5][5] += 0.125
        self.save()
        with self.assertRaisesRegex(
            ValueError, r"Top flux mismatch at step 3, x0=4, j=2"
        ):
            flux.check_flux(self.root)

    def test_velocity_discrepancy_scales_with_previous_divergence_and_height(self):
        # At y=3/8, a divergence of 1e-8 permits 3.75e-9 m/s.
        self.budgets[1][4] = 1e-8
        self.rows[8][-2] += 3 * 2e-9
        self.save()
        count, maximum = flux.check_flux(self.root)
        self.assertEqual(count, 8)
        self.assertAlmostEqual(maximum, 2e-9, delta=1e-16)
        self.rows[8][-2] += 3 * 2e-9
        self.save()
        with self.assertRaisesRegex(
            ValueError, r"Top flux mismatch at step 3, x0=4, j=1"
        ):
            flux.check_flux(self.root)

    def test_wrong_sign_at_last_section_rejected_before_output(self):
        self.rows[15][-2] *= -1
        self.save()
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err), self.assertRaises(SystemExit):
            flux.main([str(self.root)])
        self.assertEqual(out.getvalue(), "")
        self.assertIn("Top flux mismatch at step 4, x0=6, j=2", err.getvalue())

    def test_last_profile_must_still_be_complete(self):
        self.profiles.pop()
        self.save()
        with self.assertRaisesRegex(
            ValueError, r"Invalid profile at step 5, x=10, j=3"
        ):
            flux.check_flux(self.root)

    def test_snapshot_at_wrong_accepted_step(self):
        self.profiles[0][0] = 1
        self.save()
        with self.assertRaisesRegex(ValueError, r"Invalid profile at step 2, x=1, j=0"):
            flux.check_flux(self.root)

    def test_no_matching_intervals(self):
        self.meta[0][3] = 1
        self.budgets = self.budgets[:2]
        self.rows = self.rows[:8]
        self.profiles = self.profiles[:16]
        self.save()
        with self.assertRaisesRegex(
            ValueError, r"Flux comparison needs at least two seconds"
        ):
            flux.check_flux(self.root)


if __name__ == "__main__":
    unittest.main()
