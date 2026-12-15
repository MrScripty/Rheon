"""Check pressure, shear, geometry and interval alignment for cut-wall histories."""

import math
from pathlib import Path
import tempfile
import unittest

import cut_prism_history as audit
import prism_history
from test_prism_history import _voxel, _reference, _write


def partition(rows):
    for r in rows:
        for i in range(8):
            r[f"p{i}_n"] = r["pressure_n"] / 4 if i < 4 else 0.0
            r[f"s{i}_n"] = r["shear_n"] / 4 if i >= 4 else 0.0
    return rows


class CutPrismTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.ref = Path(tmp.name) / "ref.csv"
        self.trial = Path(tmp.name) / "trial.csv"
        self.mesh = partition([dict(shape="square", **r) for r in _reference()])
        self.run = partition(
            [dict(**r, shape="square", min_wet_fraction=0.25) for r in _voxel()]
        )
        for r in self.run:
            r["shift_x_cells"] = 0.25
        for r in self.mesh:
            r["shift_m"] = 0.25 / 8

    def read(self):
        _write(self.trial, self.run)
        _write(self.ref, self.mesh)
        return audit.compare(self.ref, self.trial)

    def test_fractional_position_and_band_stress(self):
        r = self.read()
        self.assertEqual(r["shift_m"], 1 / 32)
        self.assertEqual(r["ramp_bands"]["pressure"]["mean_pa"], [3.0] * 4 + [0.0] * 4)
        self.assertEqual(r["hold_bands"]["shear"]["mean_pa"], [0.0] * 4 + [1.0] * 4)
        self.assertEqual(r["ramp_bands"]["pressure"]["rms_error_pa"], 0)
        self.assertEqual(r["hold_terms_n"]["normal_n"], 1 / 8)
        self.assertEqual(r["hold"]["applied_drag"]["mean_error_n"], 11 / 16)

    def test_cancellation_can_hide_large_local_error(self):
        for row in self.run:
            row["p0_n"] += 0.5
            row["p1_n"] -= 0.5
        r = self.read()
        self.assertEqual(r["hold"]["pressure"]["rms_error_n"], 0)
        self.assertEqual(r["hold_bands"]["pressure"]["rms_error_pa"], 2.0)
        self.assertEqual(r["hold_bands"]["pressure"]["mean_error_pa"][:2], [4.0, -4.0])

    def test_aperture_rule_is_explicit_and_constant_for_the_history(self):
        for row in self.run:
            row["scheme"] = "donor-aperture"
        self.assertEqual(self.read()["scheme"], "donor-aperture")
        self.run[-1]["scheme"] = "donor"
        with self.assertRaisesRegex(ValueError, "settings"):
            self.read()

    def test_wall_rules_are_exclusive_and_only_for_cut_wall_histories(self):
        for scheme in (
            "centered-corner",
            "donor-corner",
            "centered-wedge",
            "donor-wedge",
        ):
            for row in self.run:
                row["scheme"] = scheme
            self.assertEqual(self.read()["scheme"], scheme)
            _write(self.trial, [dict(row, scheme=scheme) for row in _voxel()])
            with self.assertRaisesRegex(ValueError, "scheme"):
                prism_history.production(self.trial)
        self.run[-1]["scheme"] = "donor-aperture"
        with self.assertRaisesRegex(ValueError, "settings"):
            self.read()
        for scheme in (
            "corner",
            "donor-aperture-corner",
            "centered-corner-aperture",
            "wedge",
            "donor-wedge-corner",
        ):
            for row in self.run:
                row["scheme"] = scheme
            with self.assertRaisesRegex(ValueError, "scheme"):
                self.read()

    def test_require_consistent_placement_orientation_and_clock(self):
        for key, value in [
            ("shape", "diamond"),
            ("shift_x_cells", -0.25),
            ("time_s", math.nextafter(0.03125, 1)),
            ("min_wet_fraction", 0.5),
            ("p0_n", 0.0),
        ]:
            with self.subTest(key=key):
                saved = self.run[0][key]
                self.run[0][key] = value
                with self.assertRaises(ValueError):
                    self.read()
                self.run[0][key] = saved
        for row in self.mesh:
            row["shape"] = "diamond"
        with self.assertRaisesRegex(ValueError, "shapes differ"):
            self.read()

    def test_reject_wrong_geometry_and_forces_even_at_consistent_totals(self):
        for row in self.run:
            row["min_wet_fraction"] = 0.75
        with self.assertRaisesRegex(ValueError, "wet fraction"):
            self.read()
        for row in self.run:
            row["min_wet_fraction"] = 0.25
        self.mesh[0]["s4_n"] -= 1.0
        self.mesh[0]["s0_n"] += 1.0
        with self.assertRaisesRegex(ValueError, "aligned face"):
            self.read()

    def test_disconnected_tips_and_wet_area(self):
        f = audit.minimum_wet_fraction
        self.assertEqual(f("square", 32, 0.0), 1.0)
        self.assertEqual(f("square", 32, -0.25), 0.25)
        # The wet corner in each cut cell of the unit square has legs 2−√2.
        self.assertAlmostEqual(f("diamond", 8, 0.0), 0.5 * (2 - math.sqrt(2)) ** 2)
        for n, shift in [(24, 0.25), (64, 0.5), (8, -0.5)]:
            with self.assertRaisesRegex(ValueError, "disconnected"):
                f("diamond", n, shift)

    def test_cut_momentum_is_checked_independently_of_section_flux(self):
        self.run[-1]["momentum_after_ns"] -= 1 / 256
        with self.assertRaisesRegex(ValueError, "momentum closure"):
            self.read()
        self.run[-1]["exterior_pressure_ns"] -= 1 / 256
        self.read()
        for row in self.run:
            row.update(shift_x_cells=0.0, min_wet_fraction=1.0)
        with self.assertRaisesRegex(ValueError, "integrated momentum"):
            self.read()


if __name__ == "__main__":
    unittest.main()
