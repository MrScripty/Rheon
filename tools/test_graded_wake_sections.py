"""Analytical controls for cumulative and slabwise wake comparisons."""

from contextlib import redirect_stderr, redirect_stdout
import csv
import io
from itertools import pairwise
from pathlib import Path
import tempfile
import unittest

import graded_balance as balance
import graded_shear_compare as shear
import graded_wake_sections as sections
from test_backstep_wake import example
from test_graded_backstep_compare import EDGES, write
from test_graded_transport_compare import fixture


def synthetic_history(root, change_dt=False):
    """Independent U=(x+1)y+x±1 and V=3y−2x∓2 at unequal accepted steps."""
    fixture(root, "limited", samples=2, change_dt=change_dt)
    write(root / "scalar_transport.csv", "x,y,z", [("limited", "donor", "donor")])
    profiles = []
    for time, sign in ((1, 1), (2, -1)):
        for x in (5, 5.5):
            for j, (lo, hi) in enumerate(pairwise(EDGES)):
                y = (lo + hi) / 2
                profiles.append(
                    (
                        3 * time,
                        time,
                        x,
                        j,
                        y,
                        (x + 1) * y + x + sign,
                        3 * y - 2 * x - 2 * sign,
                    )
                )
    write(root / "station_profiles.csv", "step,time,x,j,y,u,v", profiles)
    for name, positions in [("shear", (1, 4, 6, 10)), ("station_shear", (5, 5.5))]:
        rows = []
        for t in (1, 2):
            for x in positions:
                for j, y in enumerate(EDGES[1:-1], 1):
                    modeled = x * y * t
                    nu = 1 / 36000
                    rows.append(
                        (
                            3 * t,
                            t,
                            x,
                            j,
                            y,
                            1,
                            0,
                            modeled,
                            nu,
                            modeled,
                            nu + modeled,
                            0,
                            0,
                        )
                    )
        write(root / f"{name}.csv", shear.SHEAR, rows)

    for name, regions in [
        ("balance", ((4, 6), (6, 10))),
        ("stations", ((4, 5), (5, 5.5), (5.5, 6))),
    ]:
        rows = []
        time = scale = 0
        first = [0.25, 0.5, 0.25] if change_dt else [0.25, 0.25, 0.5]
        for step, dt in enumerate(first + [0.25, 0.25, 0.5], 1):
            time += dt
            for a, b in regions:
                width = b - a
                for j, y in enumerate(EDGES[1:4], 1):
                    # Signed loads into the region at a, out at b.
                    forces = [
                        2 * a * j,
                        -2 * b * j,
                        a * a * j,
                        -b * b * j,
                        -a * j,
                        b * j,
                        3 * j * width,
                        0.25 * j * width,
                        2 * j * width,
                        -0.25 * width,
                    ]
                    rate = width * ((4.25 - a - b) * j - 0.25)
                    volume = -dt * width * (y + y * y / 2) if step > 1 else 0
                    rows.append(
                        [
                            step,
                            time,
                            dt,
                            a,
                            b,
                            j,
                            y,
                            scale * rate,
                            (scale + step * dt) * rate,
                        ]
                        + [step * dt * f for f in forces]
                        + [123 * width * dt, volume, 0]
                    )
            scale += step * dt
        write(root / f"{name}.csv", balance.BALANCE, rows)


class SectionsTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name) / "probe"
        synthetic_history(self.root)

    def change(self, name, index, field, value):
        with (self.root / f"{name}.csv").open(newline="") as stream:
            header, *rows = csv.reader(stream)
        rows[index][header.index(field)] = value
        write(self.root / f"{name}.csv", ",".join(header), rows)

    def rejected(self, diagnostic):
        output, error = io.StringIO(), io.StringIO()
        with (
            redirect_stdout(output),
            redirect_stderr(error),
            self.assertRaises(SystemExit) as raised,
        ):
            sections.main([str(self.root), "--window", "1"])
        self.assertEqual(raised.exception.code, 2)
        self.assertTrue(
            error.getvalue().rstrip().endswith(diagnostic), error.getvalue()
        )
        self.assertEqual(output.getvalue(), "")

    def test_signed_loads_and_clock_over_unequal_widths_and_steps(self):
        output = io.StringIO()
        with redirect_stdout(output):
            sections.main([str(self.root), "--window", "2"])
        rows = list(csv.DictReader(io.StringIO(output.getvalue())))
        self.assertEqual(len(rows), 12)
        self.assertEqual([r["x0"] for r in rows[::3]], ["4", "5", "5.5", "4"])
        for i, row in enumerate(rows):
            a, b = ((4, 5), (5, 5.5), (5.5, 6), (4, 6))[i // 3]
            j = i % 3 + 1
            self.assertEqual(row["mode"], "limited")
            self.assertEqual(row["scalar_x"], "limited")
            self.assertEqual(row["case"], "probe")
            self.assertEqual(row["run_flux_checks"], "15")
            self.assertEqual(float(row["run_max_flux_error_m_s"]), 0.0)
            # dt-weighted mean step number is 3.75, arithmetic mean is 3.5.
            self.assertEqual(float(row["advective_pa"]), -7.5 * j)
            self.assertEqual(float(row["pressure_pa"]), -3.75 * (a + b) * j)
            self.assertEqual(float(row["normal_pa"]), 3.75 * j)
            self.assertEqual(float(row["top_modeled_pa"]), 7.5 * j)
            self.assertEqual(float(row["top_molecular_pa"]), 0.9375 * j)
            self.assertEqual(float(row["top_advection_pa"]), 11.25 * j)
            self.assertEqual(float(row["wall_pa"]), -0.9375)
            self.assertEqual(float(row["top_centered_pa"]), 123)
            self.assertEqual(float(row["residual_ns"]), 0)
            self.assertEqual(
                float(row["station_shear_change_pa"]), 1.5 * (b - a) * EDGES[j]
            )
            self.assertEqual(float(row["floor_pressure_pa"]), -0.5 * EDGES[j])

    def test_velocity_changes_integrate_the_linear_profiles_above_point_one(self):
        rows = sections.summarize(self.root, 2)
        outer = rows[-1]
        self.assertEqual(outer["top_v_m_s"], -1.3125)
        self.assertAlmostEqual(outer["delta_top_v_m_s"], (-1.5 + 0.10625) * 0.875)
        # V changes by 3 dy, while dU/dx=y+1 gives a downward flux.
        self.assertAlmostEqual(outer["delta_v_m_s"], 2.7)
        self.assertAlmostEqual(outer["delta_v_from_u_m_s"], -1.395)
        # On [4,5], U_left²-U_right² equals -11y² - 20y - 9.
        self.assertAlmostEqual(rows[2]["axial_slab_pa"], -21.663)
        self.assertEqual(outer["left_u"], 9.0)
        self.assertEqual(outer["right_u"], 13.0)

    def test_late_nonadditive_auxiliary_term_rejected_before_any_output(self):
        self.change("stations", -1, "top_centered_ns", 0)
        self.rejected("Nonadditive top_centered_ns at step 6, j=3")

    def test_each_shared_end_cancels_even_for_the_same_sum_of_loads(self):
        self.change("stations", 3, "left_pressure_ns", 8.25)
        self.change("stations", 3, "left_advective_ns", 0.5)
        self.rejected("Unbalanced advective at step 1, j=1")

    def test_balanced_partition_still_requires_local_momentum_closure(self):
        # Equal and opposite slope changes leave the aggregate unaltered.
        self.change("stations", 0, "top_advection_ns", 1.75)
        self.change("stations", 3, "top_advection_ns", -0.625)
        self.rejected("Momentum imbalance at step 1, x0=4, j=1")

    def test_equal_storage_offsets_within_one_step_are_not_a_history(self):
        for k, offset in [(9, 1), (12, -1)]:
            for key in ("before_ns", "after_ns"):
                with (self.root / "stations.csv").open(newline="") as f:
                    row = list(csv.DictReader(f))[k]
                self.change("stations", k, key, float(row[key]) + offset)
        self.rejected("Discontinuous storage at step 2, region (4, 5, 1)")

    def test_mismatched_profile_flux_checks_the_next_interval(self):
        self.change("station_profiles", 0, "u", 99.0)
        with self.assertRaisesRegex(
            ValueError, r"^Top flux mismatch at step 4, x0=4, j=1 "
        ):
            sections.summarize(self.root, 1)

    def test_station_rows_follow_the_accepted_clock(self):
        self.change("stations", 1, "time", 0.125)
        self.rejected("Station clock mismatch at step 1, region (4, 5, 2)")

    def test_clock_digest_includes_intervals_inside_each_second(self):
        # Both windows retain one case-wide fingerprint.
        rows = sections.summarize(self.root, 1)
        digests = {r["clock_sha256"] for r in rows}
        self.assertEqual(len(digests), 1)
        self.assertEqual(len(next(iter(digests))), 64)
        self.assertEqual(rows[12]["first_step"], 4)
        self.assertEqual(rows[12]["left_u"], (4 + 1) * 0.125 + 4 - 1)

        synthetic_history(self.root, change_dt=True)
        shifted = sections.summarize(self.root, 1)
        self.assertNotIn(shifted[0]["clock_sha256"], digests)
        self.assertEqual(rows[0]["inlet_sha256"], shifted[0]["inlet_sha256"])
        self.assertEqual(rows[0]["last_step"], shifted[0]["last_step"])

    def test_signed_slab_terms_cancel_floor_and_keep_tap_estimates_separate(self):
        rows = sections.summarize(self.root, 2, example())
        for r in rows:
            storage = sum(
                r[f"slab_{term}_pa"]
                for term in (
                    "advective",
                    "pressure",
                    "normal",
                    "top_advection",
                    "top_molecular",
                    "top_modeled",
                )
            )
            self.assertAlmostEqual(storage, r["slab_storage_pa"])
            self.assertAlmostEqual(r["slab_residual_pa"], 0)
            self.assertAlmostEqual(
                r["observed_station_shear_change_pa"],
                (r["x1"] - r["x0"]) * r["y"] / 100,
            )
        first = rows[0]
        # First face at .125 H. Between zero and .125 H molecular
        # traction exactly balances the floor, hence no net slab change.
        self.assertAlmostEqual(first["slab_top_molecular_pa"], 0)
        self.assertAlmostEqual(first["slab_pressure_pa"], -3.75 * 9 * 0.2)
        half = rows[1]
        self.assertAlmostEqual(half["observed_delta_v_m_s"], -0.12)
        self.assertAlmostEqual(half["observed_floor_pressure_pa"], -0.005)
        self.assertAlmostEqual(half["floor_pressure_pa"], -0.25)
        self.assertAlmostEqual(half["slab_top_advection_pa"], 11.25 * (2 - 0.8))

    def test_station_order_is_part_of_the_contract(self):
        self.change("stations", 3, "x1", 5.25)
        self.rejected("Invalid station coordinates at step 1, region (5, 5.5, 1)")

    def test_extra_station_snapshot_or_balance_rejected(self):
        for name in ("station_shear", "station_profiles", "stations"):
            with self.subTest(name=name):
                path = self.root / f"{name}.csv"
                data = path.read_bytes()
                path.write_bytes(data + data.splitlines(keepends=True)[-1])
                self.rejected(f"Extra {name} rows after final step")
                path.write_bytes(data)

    def test_invalid_mode_and_clock_identity(self):
        self.change("transport", 2, "mode", "donor")
        self.rejected("Invalid transport mode or clock at t=2.0")

    def test_uncovered_station_layer(self):
        self.change("station_profiles", 0, "j", 1)
        self.rejected("Invalid station profile at t=1.0, x=5, j=0")

    def test_station_shear_total(self):
        self.change("station_shear", 0, "total_pa", 0)
        self.rejected("Invalid shear balance at t=1.0, x=5, j=1")


if __name__ == "__main__":
    unittest.main()
