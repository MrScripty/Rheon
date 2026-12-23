"""Analytical one-point profiles and seeded moments with exact time contrasts."""

import math
import unittest

import channel_compare as channel
from channel_dns import Reference, Sample
import channel_sampling as sampling


def linear():
    # Algebraic reference with the header's bulk value, not a wall model.
    y = (0.0, 0.25, 1.0)
    return Reference(
        y, tuple(Sample(Reference.bulk_plus + 16 * (s - 0.5), 4, 1, 2, -1) for s in y)
    )


def history(*, seed=1, count=6, offset=0.0):
    """Drifting planes at fixed bulk with unequal steps per equal-duration block."""
    bulk = Reference.bulk_plus
    config = dict(
        backend="modal",
        nx=16,
        ny=8,
        nz=8,
        re_tau=Reference.re_tau,
        init="rolls",
        seed=seed,
        amplitude=1,
        dt_limit_s=0.1,
        window_s=0.5,
        blocks=count,
        bulk_target_m_s=bulk,
    )
    blocks, planes = [], []
    for i in range(count):
        drive = 1 + i / 4 - offset / 8
        blocks.append(
            dict(
                start_s=i / 2,
                end_s=(i + 1) / 2,
                steps=10 + i,
                retries=0,
                divergence_s_inv=0,
                impulse_defect_ns=0,
                bulk_start=bulk,
                bulk_end=bulk,
                drive_pa_m=drive,
                low_pa=drive - 0.25,
                high_pa=drive + 0.25,
                before_j=0,
                after_j=0,
                body_j=1,
                dissipation_j=1,
                explicit_j=0,
                advection_loss_j=0,
                projection_loss_j=0,
            )
        )
        plane = []
        for j in range(8):
            y = (2 * min(j, 7 - j) + 1) / 8
            # Opposing drifts cancel in the bulk. Reverse the covariance
            # sign above centre to express the same inward flux on each side.
            u = bulk + 16 * (y - 0.5) + (i + offset) * (1 if y < 0.5 else -1)
            uv = (-1 + offset / 2) * (1 if j < 4 else -1)
            plane.append((u, 0, 0, u * u + 4, 1, 2, uv))
        planes.append(plane)
    return channel.Series(config, blocks, planes)


class SlabTests(unittest.TestCase):
    def test_break_inside_slab_and_clipped_endpoints(self):
        # g=min(4y,1) has a break at y=1/4. Integrate exactly through
        # that knee, including a partial segment at each end.
        y = (0.0, 0.25, 1.0)
        data = Reference(
            y, tuple(Sample(g, 3 + g, 1 + g, 2, -g / 2) for g in (0, 1, 1))
        )
        for a, b, mean, extra in (
            (0, 1, 7 / 8, 13 / 192),
            (0.125, 0.625, 15 / 16, 13 / 768),
            (0.25, 1, 1, 0),
        ):
            avg, var = sampling.slab(data, a, b)
            self.assertEqual(avg, Sample(mean, 3 + mean, 1 + mean, 2, -mean / 2))
            self.assertAlmostEqual(var, extra)

    def test_mean_variation_is_stable_at_large_offsets(self):
        base = float(2**30)
        data = Reference(
            (0.0, 1.0), (Sample(base, 1, 2, 3, 0), Sample(base + 3, 1, 2, 3, 0))
        )
        avg, extra = sampling.slab(data, 0, 1)
        self.assertEqual(avg.u, base + 1.5)
        self.assertAlmostEqual(extra, 0.75)

    def test_invalid_slab(self):
        for bounds in ((0, 0), (0.25, 0.125), (-1, 0), (0, 1.1), (0, math.nan)):
            with self.assertRaises(ValueError):
                sampling.slab(linear(), *bounds)

    def test_slab_integral_and_folded_moments(self):
        data = sampling.analyse(history(), linear(), start=0, end=2)
        s = data["summary"]
        self.assertAlmostEqual(s["slab_bulk"], Reference.bulk_plus)
        self.assertAlmostEqual(s["u_slab_shift_pct"], 0)
        self.assertAlmostEqual(s["u_slab_rms"], 1.5)
        self.assertAlmostEqual(s["uu_slab_rms"], 1.25)
        self.assertAlmostEqual(s["uu_slab_relative_pct"], 31.25)
        self.assertAlmostEqual(s["uu_pooled_rms"], 1 / 12)
        self.assertAlmostEqual(s["uv_slab_relative_pct"], 0)
        for j, r in enumerate(data["profiles"]):
            self.assertEqual((r["y_lo"], r["y_hi"]), (j / 4, (j + 1) / 4))
            self.assertAlmostEqual(r["uv"], -1)
            self.assertAlmostEqual(r["mean_variance"], 16 / 12)
            self.assertAlmostEqual(r["pooled_uu"], 4 + 16 / 12)
            # The temporal variance of i = 0,1,2,3 adds 1.25. Averaging
            # the two separately centred windows would add only 0.25.
            self.assertAlmostEqual(r["uu"], 5.25)

    def test_nonzero_reference_shift_and_zero_denominator(self):
        # Only the first of four bins crosses the kink. The centre
        # sees 1 and the true slab average is 3/4.
        ref = Reference((0, 0.125, 1), tuple(Sample(u, 1, 2, 3, 0) for u in (0, 1, 1)))
        data = sampling.analyse(history(), ref, start=0, end=2)
        self.assertEqual(data["summary"]["u_slab_shift_pct"], 12.5)
        self.assertIsNone(data["summary"]["uv_slab_relative_pct"])
        self.assertAlmostEqual(data["summary"]["uv_slab_rms"], 1)
        self.assertIsNone(data["drift"]["uv_relative_pct"])


class IntervalTests(unittest.TestCase):
    def test_default_windows_end_at_selected_stop(self):
        data = sampling.analyse(history(), linear(), start=0, end=2)
        self.assertEqual(data["earlier"]["drive_pa_m"], 1.125)
        self.assertEqual(data["later"]["drive_pa_m"], 1.625)
        self.assertAlmostEqual(data["earlier"]["uu_slab_rms"], 0.25)
        self.assertAlmostEqual(data["later"]["uu_slab_rms"], 0.25)
        delta = data["drift"]
        for k in ("wall_pa", "low_pa", "high_pa", "drive_pa_m"):
            self.assertEqual(delta[k], 0.5)
        self.assertAlmostEqual(delta["wall_force_n"], 8 * math.pi**2)
        self.assertAlmostEqual(delta["bulk"], 0)
        self.assertAlmostEqual(delta["u_rms"], 2)
        self.assertAlmostEqual(delta["uu_rms"], 0)
        self.assertAlmostEqual(
            delta["u_relative_pct"], 200 / math.sqrt(Reference.bulk_plus**2 + 20)
        )

    def test_trailing_windows_can_be_shorter_than_selection(self):
        series = history()
        series.config.update(lx_m=8 * math.pi, lz_m=3 * math.pi)
        data = sampling.analyse(series, linear(), start=0, end=2.5, window=0.5)
        self.assertEqual(data["summary"]["drive_pa_m"], 1.5)
        for key, a, b in (("earlier", 1.5, 2), ("later", 2, 2.5)):
            self.assertEqual((data[key]["start_s"], data[key]["end_s"]), (a, b))
        self.assertEqual(data["drift"]["drive_pa_m"], 0.25)
        self.assertAlmostEqual(data["drift"]["wall_force_n"], 12 * math.pi**2)

    def test_second_seed_matches_the_selected_window(self):
        other = history(seed=17, count=5, offset=1)
        data = sampling.analyse(history(), linear(), start=0.5, end=2.5, other=other)
        diff = data["seed_change"]
        self.assertEqual(data["other"]["summary"]["seed"], 17)
        self.assertAlmostEqual(diff["drive_pa_m"], -0.125)
        self.assertAlmostEqual(diff["wall_force_n"], -2 * math.pi**2)
        self.assertAlmostEqual(diff["u_rms"], 1)
        self.assertAlmostEqual(diff["resolved_uv"], 0.5)
        self.assertAlmostEqual(diff["uv_relative_pct"], 50)
        self.assertAlmostEqual(data["other"]["drift"]["drive_pa_m"], 0.5)

    def test_reject_confounded_seed_comparisons(self):
        for change in (
            dict(seed=1),
            dict(cw=0.5),
            dict(nx=32),
            dict(amplitude=0),
            dict(window_s=0.25),
            dict(dt_limit_s=0.05),
            dict(backend="cpu-mg"),
        ):
            b = history(seed=17)
            b.config.update(change)
            with (
                self.subTest(change=change),
                self.assertRaisesRegex(ValueError, "seed|Seed"),
            ):
                sampling.analyse(history(), linear(), start=0, end=2, other=b)
        short = history(seed=2, count=3)
        with self.assertRaises(ValueError):
            sampling.analyse(history(), linear(), start=0, end=2, other=short)

    def test_no_partial_overlapping_or_out_of_range_selections(self):
        for a, b, width in (
            (0, 2.5, None),
            (0, 0, None),
            (0.5, 2, 1),
            (0.25, 1, None),
            (0, 2.25, 0.5),
            (0, 1, 0.25),
            (0, 1, 0),
            (0.5, 3.5, 0.5),
            (-0.5, 1, 0.5),
            (0, 1, math.inf),
            (math.nan, 1, 0.5),
        ):
            with self.subTest(a=a, b=b, width=width), self.assertRaises(ValueError):
                sampling.analyse(history(), linear(), start=a, end=b, window=width)
        s = history()
        s.config.update(init="laminar", amplitude=0.0)
        with self.assertRaises(ValueError):
            sampling.analyse(s, linear(), start=0, end=2)


if __name__ == "__main__":
    unittest.main()
