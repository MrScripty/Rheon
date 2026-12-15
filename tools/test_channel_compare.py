"""Exercise the channel CSV and moment algebra without fetching DNS data."""

import csv
from itertools import product
import math
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest

import channel_compare as channel
from channel_dns import Sample


def reference(re_tau=24.0, bulk=8.0):
    # A linear reference makes the sample locations and folded mean explicit.
    return SimpleNamespace(
        re_tau=re_tau, bulk_plus=bulk, at=lambda y: Sample(16 * y, 4, 1, 2, -1)
    )


def history(*, wale=False, bulk=False, full=False, window=0.5):
    """Three equal windows with unequal step counts and analytic moments.

    These are algebraic samples, including deliberately nonzero plane means
    in all three directions to exercise centring. The unregulated bulk speed
    rises at 0.5 m/s² while the regulated case varies the drive instead.
    """
    rows = []
    for i in range(3):
        steps = 2 << i
        drive = 1 + i / 4 if bulk else 1
        acceleration = 0 if bulk else 0.5
        wall = drive - acceleration
        start = 8 + i * window * acceleration
        end = 8 + (i + 1) * window * acceleration
        block = dict(
            backend="modal",
            nx=16,
            ny=8,
            nz=8,
            re_tau=24,
            init="rolls",
            seed=7,
            amplitude=1,
            dt_limit_s=window / 2,
            window_s=window,
            blocks=3,
            block=i + 1,
            start_s=i * window,
            end_s=(i + 1) * window,
            steps=steps,
            retries=i,
            dt_min_s=window / steps,
            dt_max_s=window / steps,
            iterations=steps,
            divergence_s_inv=1e-10,
            courant=0.2,
            impulse_defect_ns=0,
            bulk_start=start,
            bulk_end=end,
            low_pa=wall - 0.125,
            high_pa=wall + 0.125,
            before_j=24000 + i * 256,
            after_j=24000 + (i + 1) * 256,
            body_j=1024,
            dissipation_j=776,
            explicit_j=32,
            advection_loss_j=16,
            projection_loss_j=8,
        )
        for j in range(8):
            sign = 1 if j < 4 else -1
            u = (start + end) / 2 + sign
            v = sign * (i - 1) / 2
            w = i
            row = dict(
                **block,
                j=j,
                y=(2 * j + 1) / 8,
                u=u,
                v=v,
                w=w,
                uu=u * u + (2 if j < 4 else 6),
                vv=v * v + 1,
                ww=w * w + 2,
                uv=u * v + (-0.5 if j < 4 else 1.5),
            )
            if wale:
                row.update(
                    cw=0.375, nu_t_mean=(i + 1) * 0.001, nu_t_peak=(5 - i) * 0.001
                )
            if bulk:
                row.update(bulk_target_m_s=8, drive_pa_m=drive)
            if full:
                row.update(lx_m=8 * math.pi, lz_m=3 * math.pi)
            rows.append(row)
    return rows


class ChannelComparisonTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.path = Path(directory.name) / "channel.csv"

    def read(self, rows):
        with self.path.open("w", newline="", encoding="utf8") as out:
            writer = csv.DictWriter(out, fieldnames=list(rows[0]))
            writer.writeheader()
            writer.writerows(rows)
        return channel.read(self.path)

    def test_laminar_discrete_equilibrium_against_continuum_without_dns(self):
        # For h=1/4 and nu=1/24 the wall slope fixes u[0]=3. Each
        # successive velocity jump decreases by h²/nu=1.5 to the centre.
        rows = history()[:8]
        speeds = [3, 7.5, 10.5, 12, 12, 10.5, 7.5, 3]
        volume = 16 * math.pi**2
        kinetic = 0.5 * volume * sum(u * u for u in speeds) / len(speeds)
        for row, u in zip(rows, speeds, strict=True):
            row.update(
                init="laminar",
                amplitude=0,
                blocks=1,
                bulk_start=8.25,
                bulk_end=8.25,
                low_pa=1,
                high_pa=1,
                before_j=kinetic,
                after_j=kinetic,
                body_j=volume * (8.25 - 0.125) / 2,
                dissipation_j=volume * 8.25 / 2,
                explicit_j=volume * 0.125 / 2,
                advection_loss_j=0,
                projection_loss_j=0,
                u=u,
                v=0,
                w=0,
                uu=u * u,
                vv=0,
                ww=0,
                uv=0,
            )
        s = channel.compare(self.read(rows))["summary"]
        self.assertEqual(s["bulk_ref"], 8)
        self.assertEqual(s["bulk_bias_pct"], 3.125)
        self.assertEqual(s["u_rms"], 0.1875)
        self.assertEqual(s["reference_slope_pa"], 0.9375)
        self.assertEqual(s["sampled_slope_pa"], 1)
        self.assertEqual(s["wall_sampling_gap_pa"], 0)
        self.assertEqual(s["resolved_tke"], 0)
        self.assertNotIn("uv_relative_pct", s)

    def test_centre_each_wall_after_time_averaging_then_reflect_covariance(self):
        result = channel.compare(self.read(history()), reference(), end=1)
        self.assertEqual(len(result["profiles"]), 4)
        for j, row in enumerate(result["profiles"]):
            self.assertEqual(row["y_plus"], 3 + 6 * j)
            self.assertEqual(row["ref_u"], 2 + 4 * j)
            self.assertEqual(row["u"], 8.25)
            # Between-block mean differences (1/4, ±1/2, 1) contribute
            # one quarter of their outer product to the central moments.
            self.assertEqual(row["uu"], 4 + 1 / 64)
            self.assertEqual(row["vv"], 1 + 1 / 16)
            self.assertEqual(row["ww"], 2 + 1 / 4)
            self.assertEqual(row["uv"], -1 + 1 / 32)
        s = result["summary"]
        self.assertEqual(s["resolved_tke"], (7 + 1 / 64 + 1 / 16 + 1 / 4) / 2)
        self.assertEqual(s["uv_rms"], 1 / 32)
        self.assertEqual(s["uv_relative_pct"], 3.125)
        self.assertAlmostEqual(s["u_rms"], math.sqrt(20 + 0.25**2))

    def test_nonsteady_bulk_and_friction_use_measured_wall_load(self):
        s = channel.compare(self.read(history()), reference())["summary"]
        self.assertEqual(s["bulk_change"], 0.75)
        self.assertEqual(s["bulk"], 8.375)
        self.assertEqual(s["bulk_bias_pct"], 4.6875)
        self.assertEqual((s["low_pa"], s["high_pa"], s["wall_pa"]), (0.375, 0.625, 0.5))
        self.assertAlmostEqual(s["cf"], 1 / 8.375**2)
        self.assertEqual(s["cf_ref"], 2 / 8**2)
        self.assertEqual(s["steps"], 14)
        self.assertEqual(s["retries"], 3)
        self.assertEqual(s["kinetic_change_j"], 768)
        self.assertEqual(s["body_j"], 3072)
        self.assertEqual(s["projection_loss_j"], 24)

    def test_select_only_whole_blocks(self):
        series = self.read(history())
        s = channel.compare(series, reference(), start=0.5, end=1.0)["summary"]
        self.assertEqual((s["start_s"], s["end_s"], s["steps"]), (0.5, 1.0, 4))
        self.assertEqual(s["kinetic_change_j"], 256)
        self.assertEqual(s["resolved_uv"], -1)
        for start, end in [
            (0, 0),
            (0.5, 0.5),
            (1, 0.5),
            (-0.5, 1),
            (0, 2),
            (0.25, 1),
            (0, 0.75),
        ]:
            with (
                self.subTest(start=start, end=end),
                self.assertRaisesRegex(
                    ValueError, "window selection|selected interval"
                ),
            ):
                channel.compare(series, reference(), start=start, end=end)

    def test_short_window_still_requires_a_complete_clock(self):
        rows = history(window=1e-9)
        series = self.read(rows)
        report = channel.compare(series, reference(), end=3e-9)
        self.assertEqual(report["summary"]["steps"], 14)
        with self.assertRaisesRegex(ValueError, "window selection"):
            channel.compare(series, reference(), start=0.25e-9)
        rows[0]["end_s"] = 0.0
        with self.assertRaisesRegex(ValueError, "block end"):
            self.read(rows)

    def test_optional_columns_follow_the_driver_order(self):
        for wale, bulk, full in product([False, True], repeat=3):
            with self.subTest(wale=wale, bulk=bulk, full=full):
                series = self.read(history(wale=wale, bulk=bulk, full=full))
                s = channel.compare(series, reference(), start=0.5)["summary"]
                self.assertEqual(s["bulk_change"], 0 if bulk else 0.5)
                self.assertEqual(s["drive_pa_m"], 1.375 if bulk else 1.0)
                self.assertEqual("lx_m" in s, full)
                self.assertEqual("bulk_target_m_s" in s, bulk)
                self.assertEqual("cw" in s, wale)
                if wale:
                    self.assertAlmostEqual(s["nu_t_mean"], 0.0025)
                    self.assertAlmostEqual(s["nu_t_peak"], 0.004)

    def test_dns_identity_required_for_perturbed_channel(self):
        series = self.read(history(bulk=True))
        for ref, diagnostic in [
            (None, "Supply --dns"),
            (reference(re_tau=25), "DNS friction Reynolds number"),
            (reference(bulk=9), "DNS bulk target"),
        ]:
            with (
                self.subTest(reason=diagnostic),
                self.assertRaisesRegex(ValueError, diagnostic),
            ):
                channel.compare(series, ref)

    def test_corrupt_budgets_metadata_and_moments(self):
        for i, key, value, reason in [
            (0, "projection_loss_j", 9, "kinetic energy"),
            (0, "low_pa", 1, "pressure and wall impulse"),
            (0, "dissipation_j", -1, "Negative dissipation_j"),
            (0, "courant", 0.8, "stability"),
            (0, "impulse_defect_ns", 1, "closure"),
            (0, "dt_min_s", 0.3, "clock"),
            (0, "dt_limit_s", 1e-12, "configuration"),
            (0, "retries", 15, "clock"),
            (0, "end_s", 0.6, "block end"),
            (8, "before_j", 20000, "window continuity"),
            (8, "seed", 1234, "Channel settings changed"),
            (8, "block", 1, "Out of sequence"),
            (3, "iterations", 4, "row metadata"),
            (3, "j", 1, "plane order"),
            (3, "y", 0.7, "wall-normal coordinate"),
            (3, "vv", 0, "Negative velocity variance"),
            (3, "uv", 10, "Invalid velocity covariance"),
            (3, "ww", math.nan, "Nonfinite ww"),
        ]:
            rows = history()
            rows[i][key] = value
            with self.subTest(key=key), self.assertRaisesRegex(ValueError, reason):
                self.read(rows)

    def test_missing_or_extra_rows(self):
        rows = history()
        for data, reason in [
            (rows[:-1], "Incomplete channel row"),
            (rows[:-8], "Incomplete channel row"),
            (rows[:2] + rows[3:], "plane order"),
            (rows + rows[-1:], "trailing rows"),
        ]:
            with (
                self.subTest(length=len(data)),
                self.assertRaisesRegex(ValueError, reason),
            ):
                self.read(data)

    def test_invalid_control_or_model_data(self):
        for key, value, reason in [
            ("cw", 0, "configuration"),
            ("nu_t_mean", 0.006, "eddy statistics"),
            ("lx_m", 4 * math.pi, "streamwise length"),
            ("lz_m", 2 * math.pi, "spanwise length"),
            ("bulk_target_m_s", 9, "controlled speed"),
            ("drive_pa_m", 1.25, "pressure and wall impulse"),
            ("u", 8.9, "mean bulk speed"),
        ]:
            rows = history(wale=True, bulk=True, full=True)
            rows[0][key] = value
            with self.subTest(key=key), self.assertRaisesRegex(ValueError, reason):
                self.read(rows)


if __name__ == "__main__":
    unittest.main()
