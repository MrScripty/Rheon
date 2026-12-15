"""Known stage means and independent clipped wall power checks."""

import math
from pathlib import Path
import tempfile
import unittest

try:
    import numpy as np

    import cut_prism_history
    import prism_stage_work
    from test_prism_corner_flux import example
    from test_prism_history import _voxel, _write
except ModuleNotFoundError as exc:
    if exc.name != "numpy":
        raise
    np = None


def _fixture(n=32, shift=0.0, shape="diamond", scheme="centered-corner"):
    # Choose uniform signed X force per area. The square carries pressure
    # on vertical faces only and X shear on horizontal faces only.
    diamond = shape == "diamond"
    run = []
    for row in _voxel():
        change = row["prescribed_change_ns"]
        row["prescribed_change_ns"] *= 8 / n
        row["exterior_pressure_ns"] += change - row["prescribed_change_ns"]
        row.update(
            n=n,
            scheme=scheme,
            shift_x_cells=shift,
            shape=shape,
            min_wet_fraction=cut_prism_history.minimum_wet_fraction(shape, n, shift),
        )
        for k in range(8):
            row[f"p{k}_n"] = row["pressure_n"] * (1 / 8 if diamond else (k < 4) / 4)
            row[f"s{k}_n"] = row["shear_n"] * (1 / 8 if diamond else (k >= 4) / 4)
        run.append(row)
    patches = []
    for i, j, x, y, sx, sy, *_ in example(n, shift, shape)[-1]:
        a = math.hypot(sx, sy) / 4
        for layer in range(4):
            meta = [
                shape,
                n,
                shift,
                4,
                scheme,
                len(patches),
                int(i),
                int(j),
                layer,
                x,
                y,
                (layer + 0.5) / 4,
                sx / 4,
                sy / 4,
                0.0,
            ]
            for pressure, density in ((1.5, 8.0), (3.5, 9.0)):
                pa = -np.sign(sx) * pressure * (math.sqrt(2) if diamond else 2)
                tx = 0.5 if diamond else float(sx == 0)
                ty = -tx * np.sign(sx * sy)
                meta.extend([pa, tx, ty, 0.0, density * a])
            patches.append(dict(zip(prism_stage_work._HEADER, meta, strict=True)))
    return patches, run


@unittest.skipIf(np is None, "requires NumPy")
class StageWorkTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.work = Path(tmp.name) / "work.csv"
        self.history = Path(tmp.name) / "history.csv"

    def read(self, patches, run):
        _write(self.work, patches)
        _write(self.history, run)
        return prism_stage_work.compare(self.work, self.history)

    def test_pressure_signs_layer_means_and_clipped_power(self):
        for shift in (-0.25, 0.0, 0.25):
            records = self.read(*_fixture(64, shift))
            for w, load, power in (("ramp", 1.5, 8.0), ("hold", 3.5, 9.0)):
                groups = records[w]
                for key, area in (("all", 1.0), ("fixed", 0.25), ("two", 0.125)):
                    row = groups[key]
                    self.assertEqual(row["layer_patches"], 4 * row["patches"])
                    self.assertAlmostEqual(row["area_m2"], area)
                    self.assertAlmostEqual(row["pressure_n"], area * load)
                    self.assertAlmostEqual(row["shear_n"], area / 2)
                    self.assertAlmostEqual(row["shear_w"], area * power)
                    for metric, value in row.items():
                        parts = [
                            groups[key + "_" + c][metric]
                            for c in ("mixed", "adjacent", "single")
                        ]
                        self.assertAlmostEqual(sum(parts), value)
                self.assertEqual(groups["two_mixed"]["patches"], 4 if shift else 0)
                if not shift:
                    f = 8 * math.sqrt(2) - 11
                    self.assertEqual(groups["triangle_all"]["patches"], 44)
                    self.assertEqual(groups["corner_outer2"]["patches"], 4)
                    self.assertAlmostEqual(
                        groups["corner_outer2"]["shear_w"],
                        power * 4 * math.sqrt(2) * f / 64,
                    )

    def test_aligned_square_and_shifted_controls(self):
        for shift in (0.0, 0.25):
            rows = self.read(*_fixture(64, shift, "square", "donor"))["hold"]
            self.assertAlmostEqual(rows["all"]["pressure_n"], 3.5)
            self.assertAlmostEqual(rows["two"]["area_m2"], 0.25)
            self.assertAlmostEqual(rows["fixed"]["shear_w"], 4.5)
            self.assertEqual(rows["triangle_all"]["area_m2"], 0)
            self.assertEqual(rows["corner_outer2"]["shear_w"], 0)

    def test_reject_dissipation_failures_with_unchanged_forces(self):
        for bad, reason in (
            (-1.0, "Negative wall"),
            (0.0, "Insufficient power"),
            (math.nan, "Nonfinite"),
        ):
            patches, run = _fixture()
            for p in patches:
                p["hold_w"] = bad
            with self.assertRaisesRegex(ValueError, reason):
                self.read(patches, run)

    def test_check_history_bands_even_if_total_is_unchanged(self):
        patches, run = _fixture()
        run[-1]["p0_n"] += 0.1
        run[-1]["p1_n"] -= 0.1
        with self.assertRaisesRegex(ValueError, "pressure bands"):
            self.read(patches, run)

    def test_tip_power_bound_uses_layer_area_and_only_active_legs(self):
        # Each incident upper-tip panel has projected width f/N, layer
        # area sqrt(2) f/(4N) and distance (1-f)/(2 sqrt(2) N). The
        # uniform mean traction in this fixture has squared norm 1/2.
        f = 4 * math.sqrt(2) - 5
        lower = f * (1 - f) / (16 * 0.01 * 32**2)
        for scheme in ("centered-corner", "centered-wedge", "centered-aperture"):
            patches, run = _fixture(scheme=scheme)
            tip = [p for p in patches if p["i"] == 24 and p["j"] == 21]
            self.assertEqual(len(tip), 4)
            for p in tip:
                p["hold_w"] = lower
            self.read(patches, run)
            for p in tip:
                p["hold_w"] *= 0.99
            if scheme == "centered-aperture":
                self.read(patches, run)
            else:
                with self.assertRaisesRegex(ValueError, "Insufficient power"):
                    self.read(patches, run)

    def test_reject_mixed_settings_missing_layers_and_malformed_fields(self):
        for key, bad in (
            ("patch", 1),
            ("k", 2),
            ("z_m", 0.0),
            ("scheme", "donor"),
            ("steps", 8),
            ("shape", "square"),
            ("shift_x_cells", 0.5),
            ("hold_pa", 0.0),
            ("ramp_tx_pa", 1.0),
            ("x_m", 0.1),
        ):
            with self.subTest(key=key):
                patches, run = _fixture()
                patches[0][key] = bad
                with self.assertRaises(ValueError):
                    self.read(patches, run)
        patches, run = _fixture()
        for count in (1, 4):
            with self.assertRaises(ValueError):
                self.read(patches[:-count], run)
        for row in patches[:4]:
            row["ramp_ty_pa"] += 1.0
        with self.assertRaisesRegex(ValueError, "normal component"):
            self.read(patches, run)
