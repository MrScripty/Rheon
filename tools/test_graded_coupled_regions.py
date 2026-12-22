"""Conservative wake partitions at fractional stations and shared Y faces."""

from contextlib import redirect_stdout, redirect_stderr
import csv
from hashlib import sha256
import io
from itertools import pairwise
from pathlib import Path
import struct
import tempfile
import unittest
from unittest.mock import patch

import graded_balance as balance
import graded_coupled_regions as regions
from test_graded_balance import write


FACES = (0, 0.25, 0.75, 1, 1.25, 1.75, 9)
SITES = (1, 1.5, 2, 2.5, 3, 4, 5, 5.5, 6)


def fixture(directory, addition=0, seconds=2):
    directory.mkdir()
    write(
        directory / "metadata.csv",
        balance.METADATA,
        [[2, 14, 0.75, seconds, 1, 1, 6, 3]],
    )
    write(
        directory / "inlet.csv",
        balance.INLET,
        [
            [j, a, b, int(a >= 1), 0, 1e-6, 10]
            for j, (a, b) in enumerate(pairwise(FACES))
        ],
    )
    budgets, rows, profiles, walls = [], [], [], []
    digest = sha256()
    storage = 0
    for second in range(seconds):
        # Two unequal intervals with distinct forcing. Per-second modeled
        # traction is 1/4 * 0 + 3/4 * 4 = 3 Pa before the optional increment.
        for dt, model in ((0.25, 0), (0.75, 4)):
            step = len(budgets) + 1
            time = second + (0.25 if step % 2 else 1)
            clock = [step, time, dt]
            budgets.append(clock + [1, 0, 0.3, 0.4, 8, 8, 0, 0, 0, 0])
            digest.update(struct.pack(">Qdd", *clock))
            model += addition
            change = dt * (model - 1)
            for x0, x1 in (*pairwise(SITES), (1, 6)):
                area = x1 - x0
                ends = [c * dt * x for c in (1, 2, 3) for x in (x0, -x1)]
                for j in (1, 3, 4):
                    y = FACES[j]
                    start = max(0, y - 1) + storage
                    v = -y if second else 0
                    rows.append(
                        clock
                        + [x0, x1, j, y, start * area, (start + change) * area]
                        + ends
                        + [c * dt * area for c in (4, 2, model, -1, 23, v, 0)]
                    )
            storage += change
        for i in range(36):
            walls.append([step, time, i, (i + 0.5) / 2 - 4, 0, 0, 1, 0])
        for x in (0, *SITES):
            for j in range(3 if x == 0 else 0, 6):
                centre = (FACES[j] + FACES[j + 1]) / 2
                profiles.append([step, time, x, j, centre, x, 0])
    write(directory / "growth_profiles.csv", regions.graded.PROFILES, profiles)
    write(directory / "walls.csv", regions.graded.WALLS, walls)
    write(directory / "growth_regions.csv", balance.BALANCE, rows)
    write(directory / "budgets.csv", balance.BUDGETS, budgets)
    return digest.hexdigest(), rows, budgets, profiles


class RegionTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.run = self.root / "sample"
        self.digest, self.rows, self.budgets, self.profiles = fixture(self.run)

    def rejected(self, message):
        write(self.run / "growth_regions.csv", balance.BALANCE, self.rows)
        with self.assertRaisesRegex(ValueError, message):
            regions.history(self.run, self.digest, 1)

    def test_paired_windows_and_signed_physical_loads(self):
        base, coupled = self.root / "a", self.root / "b"
        digest = fixture(base, seconds=120)[0]
        fixture(coupled, addition=2, seconds=120)
        summary = dict(
            case="checked",
            mode="limited",
            x_per_h=2,
            height=3,
            nz=1,
            clock_sha256=digest,
        )
        with patch.object(
            regions.study, "compare", return_value=([summary], [], [])
        ) as check:
            out = regions.compare(self.root, base, coupled)
            check.assert_called_once_with(self.root, base, coupled)
        self.assertEqual(len(out), 3 * 9 * 3)
        for index, row in enumerate(out):
            start = index // 27 * 40
            a, b = (*pairwise(SITES), (1, 6))[index % 27 // 3]
            j = (1, 3, 4)[index % 3]
            y = FACES[j]
            self.assertEqual(row["case"], "checked")
            self.assertEqual(
                (row["start_s"], row["end_s"], row["steps"]), (start, start + 40, 80)
            )
            self.assertEqual(
                (row["x0"], row["x1"], row["j"], row["y"], row["area_m2"]),
                (a, b, j, y, b - a),
            )
            expected = dict(
                advective_pa=-1,
                pressure_pa=-2,
                normal_pa=-3,
                top_advection_pa=4,
                top_molecular_pa=2,
                top_modeled_pa=3,
                wall_pa=-1,
                storage_pa=2,
                residual_pa=0,
                top_centered_pa=23,
                top_v_m_s=-y * (1 if start else 39 / 40),
            )
            for name, value in expected.items():
                delta = 2 if name in ("top_modeled_pa", "storage_pa") else 0
                self.assertAlmostEqual(row[f"linear_{name}"], value)
                self.assertAlmostEqual(row[f"qcr2000_{name}"], value + delta)
                self.assertEqual(row[f"delta_{name}"], delta)

    def test_pair_validation_precedes_output(self):
        output, errors = io.StringIO(), io.StringIO()
        with (
            patch.object(
                regions.study, "compare", side_effect=ValueError("Wrong scenario")
            ),
            redirect_stdout(output),
            redirect_stderr(errors),
            self.assertRaises(SystemExit) as exc,
        ):
            regions.main(["ref", "linear", "coupled"])
        self.assertEqual(exc.exception.code, 2)
        self.assertEqual(output.getvalue(), "")
        self.assertIn("Wrong scenario", errors.getvalue())

    def test_missing_duplicate_trailing_and_out_of_order(self):
        self.rows.append(self.rows[-1])
        self.rejected("Extra regional")
        self.rows.pop()
        self.rows[1], self.rows[2] = self.rows[2], self.rows[1]
        self.rejected("Incorrect region")
        self.rows[1], self.rows[2] = self.rows[2], self.rows[1]
        self.rows.pop()
        self.rejected("Missing or malformed")
        self.rows.append(self.rows[-1])
        self.rejected("Incorrect region")

    def test_bad_region_time_location_or_nonfinite_impulse(self):
        for col in range(7):
            with self.subTest(col=col):
                self.rows[4][col] += 1
                self.rejected("Incorrect region")
                self.rows[4][col] -= 1
        self.rows[-1][19] = "nan"
        self.rejected("Nonfinite")

    def test_shared_end_impulses_checked_independently(self):
        for col in (9, 10, 11, 12, 13, 14):
            with self.subTest(col=col):
                self.rows[9][col] += 1
                self.rejected("Unbalanced shared")
                self.rows[9][col] -= 1
        self.rows[24][11] += 1
        self.rejected("Unbalanced shared pressure")

    def test_check_sum_on_each_height_including_diagnostics(self):
        for name in regions.ADDITIVE:
            with self.subTest(name=name):
                col = regions.COLUMNS.index(name)
                self.rows[24][col] += 1
                self.rejected(f"Nonadditive {name}")
                self.rows[24][col] -= 1

    def test_storage_anchor_above_step_and_continuity_across_windows(self):
        for step in (3, 1):
            for r in self.rows:
                if r[0] >= step and r[5] == 4:
                    r[7] += r[4] - r[3]
                    r[8] += r[4] - r[3]
            self.rejected(f"Discontinuous storage at step {step}")

    def test_wall_independent_of_height(self):
        for row in self.rows[:27]:
            if row[5] == 3:
                row[18] += row[4] - row[3]
                row[15] -= row[4] - row[3]
        self.rejected("Wall impulse")

    def test_balanced_but_wrong_wall_impulse_at_snapshot(self):
        # Exchange wall and top impulse only at the last interval of
        # the second. Partition, shared fluxes and total remain exact.
        for row in self.rows:
            if row[0] == 2:
                row[18] += row[4] - row[3]
                row[15] -= row[4] - row[3]
        self.rejected("Floor shear mismatch at step 2")

    def test_local_wall_shear_cannot_be_swapped_between_segments(self):
        path = self.run / "walls.csv"
        with path.open(newline="") as stream:
            walls = list(csv.reader(stream))[1:]
        # Preserve the total force over 1–6 H. Only the last snapshot
        # changes, so there is no following interval to check.
        walls[36 + 10][6] = 0.5
        walls[36 + 11][6] = 1.5
        write(path, regions.graded.WALLS, walls)
        self.rejected("Floor shear mismatch at step 4")

    def test_bad_step_residual(self):
        self.rows[1][-1] = 1e-12
        self.rejected("Momentum imbalance")

    def test_top_velocity_agrees_with_next_interval(self):
        self.profiles[3][5] += 1
        write(self.run / "growth_profiles.csv", regions.graded.PROFILES, self.profiles)
        self.rejected("Top flux mismatch at step 3")

    def test_clock_match_and_full_history(self):
        with self.assertRaisesRegex(ValueError, "Regional budget clock"):
            regions.history(self.run, "bad", 1)
        with self.assertRaisesRegex(ValueError, "complete windows"):
            regions.history(self.run, self.digest, 3)
        write(self.run / "budgets.csv", balance.BUDGETS, self.budgets[:-1])
        self.rejected("Incomplete accepted clock")
        self.budgets[0][2] = 0.125
        write(self.run / "budgets.csv", balance.BUDGETS, self.budgets)
        self.rejected("Invalid accepted clock")

    def test_geometry_and_inlet(self):
        file = self.run / "inlet.csv"
        with file.open(newline="") as f:
            rows = list(csv.reader(f))[1:]
        rows[3][3] = 2
        write(file, balance.INLET, rows)
        self.rejected("Invalid budget")
        rows[3][1] = 1.01
        write(file, balance.INLET, rows)
        self.rejected("Invalid inlet")


if __name__ == "__main__":
    unittest.main()
