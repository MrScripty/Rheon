"""Analytic 24-cell fixtures for dam-break history comparison."""

from io import BytesIO
import json
import unittest

import voxel_dam_compare as dam


def frame(worker, index, blocked=True):
    rate = 60 if worker == "rheon" else 30
    t = index / rate
    model = dict(
        scenario="dam3d-block" if blocked else "dam3d-empty",
        grid=[24, 12, 8],
        extent_m=[1.2, 0.6, 0.4],
        voxels_per_m=20,
        voxel_size_m=0.05,
        transfer_x_m=0.75,
        solver="mask-voxel-mac-plic-dam-break-v2",
    )
    if worker == "rheon":
        model.update(engine="rheon", solver="Rheon · Water/Air PLIC")
    alpha = [0] * 2304
    for z in range(8):
        for y in range(6):
            row = 288 * z + 24 * y
            alpha[row : row + 6] = [1] * 6
            if blocked and 1 <= z <= 6 and y <= 2:
                alpha[row + 13 : row + 15] = [-1, -1]
    stats = dict(t_s=t, water_m3=0.036, mixed_water_m3=0, water_beyond_block_m3=0)
    if t == 1 / 30:
        # One-cell volume crosses at z=0. The rest stays upstream.
        alpha[0:2] = [0, 0.99]
        alpha[14:18] = [0.01, 0.5, 0.499, 0.001]
        stats.update(mixed_water_m3=0.999 * 0.000125, water_beyond_block_m3=0.000125)
    if not blocked and t == 1:
        alpha = [0.125] * 2304
        stats.update(mixed_water_m3=0.036, water_beyond_block_m3=0.0135)
    return dict(
        model=model if index == 0 else None,
        frame=dict(t_s=t, alpha=alpha),
        diagnostics=stats,
    )


def encode(records):
    return BytesIO(b"".join(json.dumps(r).encode() + b"\n" for r in records))


def run(worker, blocked=True):
    return encode(
        frame(worker, index, blocked)
        for index in range(61 if worker == "rheon" else 31)
    )


class DamTests(unittest.TestCase):
    def test_common_physical_times_and_inclusive_half_cutoff(self):
        rows = dam.compare(run("rheon"), run("lab"), 1)
        self.assertEqual([row["t_s"] for row in rows], [i / 30 for i in range(31)])
        for name in ("rheon", "lab"):
            self.assertEqual(rows[0][name + "_half_cells"], 288)
            self.assertAlmostEqual(rows[1][name + "_mixed_l"], 0.999 * 0.125)
            self.assertAlmostEqual(rows[1][name + "_half_water_l"], 287.49 * 0.125)
            self.assertAlmostEqual(rows[1][name + "_downstream_l"], 0.125)
            self.assertAlmostEqual(rows[1][name + "_downstream_half_water_l"], 0.0625)
            self.assertEqual(rows[1][name + "_downstream_half_cells"], 1)
            self.assertEqual(rows[2][name + "_downstream_l"], 0)

    def test_binary_surface_can_omit_all_water(self):
        end = dam.compare(run("rheon", False), run("lab", False), 1)[-1]
        self.assertEqual(end["rheon_half_cells"], 0)
        self.assertEqual(end["rheon_downstream_half_water_l"], 0)
        self.assertAlmostEqual(end["rheon_water_l"], 36)
        self.assertAlmostEqual(end["rheon_mixed_l"], 36)
        self.assertAlmostEqual(end["rheon_downstream_l"], 13.5)

    def test_all_rheon_frames_checked_including_between_lab_samples(self):
        for section, field, bad, reason in (
            ("frame", "t_s", 1 / 30, "inconsistent frame clock"),
            ("diagnostics", "t_s", 0, "inconsistent diagnostic clock"),
            ("diagnostics", "water_m3", 0, "inconsistent water_m3"),
            ("diagnostics", "mixed_water_m3", True, "inconsistent mixed_water_m3"),
            (
                "diagnostics",
                "water_beyond_block_m3",
                1,
                "inconsistent water_beyond_block_m3",
            ),
        ):
            with self.subTest(field=field):
                changed = frame("rheon", 1)
                changed[section][field] = bad
                with self.assertRaisesRegex(
                    ValueError, "^rheon frame 1: " + reason + "$"
                ):
                    dam.history(encode([frame("rheon", 0), changed]), "rheon", 1)

    def test_alpha_validation(self):
        for i, value, reason in (
            (0, False, "invalid numeric fraction"),
            (0, float("nan"), "invalid numeric fraction"),
            (0, 1.1, "invalid fraction or solid mask"),
            (301, 0, "invalid fraction or solid mask"),
            (0, 0.5, "wrong initial column"),
        ):
            with self.subTest(value=value):
                changed = frame("lab", 0)
                changed["frame"]["alpha"][i] = value
                with self.assertRaisesRegex(
                    ValueError, "^lab frame 0: " + reason + "$"
                ):
                    dam.history(encode([changed]), "lab", 1)

    def test_only_paired_complete_runs(self):
        with self.assertRaisesRegex(ValueError, "^mismatched scenes or grids$"):
            dam.compare(run("rheon"), run("lab", False), 1)
        with self.assertRaisesRegex(
            ValueError, "^lab frame 0: expected Lab dam PLIC v2$"
        ):
            dam.history(run("rheon"), "lab", 1)
        with self.assertRaisesRegex(
            ValueError, "^lab frame 31: missing, incomplete or oversized frame$"
        ):
            dam.history(run("lab"), "lab", 2)
        extra = BytesIO(run("lab").getvalue() + b"{}\n")
        with self.assertRaisesRegex(ValueError, "^lab extra data after 1 s$"):
            dam.history(extra, "lab", 1)

    def test_same_domain_and_cut_plane_required(self):
        for field, value in (
            ("transfer_x_m", 0.7),
            ("voxel_size_m", 0.025),
            ("extent_m", [1.2, 0.6, 0.3]),
        ):
            with self.subTest(field=field):
                changed = frame("rheon", 0)
                changed["model"][field] = value
                with self.assertRaisesRegex(
                    ValueError, "^rheon frame 0: inconsistent " + field + "$"
                ):
                    dam.history(encode([changed]), "rheon", 1)

    def test_duplicate_field_does_not_hide_a_corrupt_value(self):
        raw = encode([frame("lab", 0)]).getvalue()
        raw = raw.replace(b'"water_m3":', b'"water_m3": 0, "water_m3":')
        with self.assertRaisesRegex(ValueError, "^lab frame 0: duplicate JSON field$"):
            dam.history(BytesIO(raw), "lab", 1)


if __name__ == "__main__":
    unittest.main()
