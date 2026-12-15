"""Offline tests of the KTH wall profile reader and plate comparisons."""

import hashlib
import io
import math
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import plate_reference as plate


def _synthetic(re_theta=720, speed=20):
    # A change of slope at y+ = 10 makes a midpoint different from a cell mean.
    lines = [
        rf"% Re_{{\theta}} = {re_theta}",
        rf"% Re_{{\delta^*}} = {1.5 * re_theta}",
        r"% Re_{\tau} = 256",
        "% H_{12} = 1.5",
        f"% c_f = {2.0 / speed**2}",
    ]
    for j in range(513):
        u = min(j, 10) + max(0, j - 10) * ((speed - 10) / 502)
        lines.append(f"{j / 256} {j} {u} " + " ".join(map(str, range(11, 25))))
    return "\n".join(lines).encode("ascii")


class PlateReferenceTests(unittest.TestCase):
    def test_header_scales_and_interpolation(self):
        profile = plate._profile(_synthetic())
        self.assertEqual(profile.re_theta, 720)
        self.assertEqual(profile.re_tau, 256)
        self.assertEqual(profile.h12, 1.5)
        self.assertEqual(profile.cf, 0.005)
        self.assertEqual(profile.at(0), 0)
        self.assertEqual(profile.at(512), 20)
        self.assertAlmostEqual(profile.at(7.2), 7.2)
        self.assertAlmostEqual(profile.slab(0, 1), 0.5)
        self.assertAlmostEqual(profile.slab(1.25, 1.75), 1.5)
        # Integral across the kink, with endpoints between knots.
        self.assertAlmostEqual(profile.slab(8.5, 11.5), 10 - 0.375 * (1 - 10 / 502))

    def test_no_extrapolation(self):
        profile = plate._profile(_synthetic())
        for y in [-1, 513, math.nan, math.inf]:
            with self.assertRaisesRegex(ValueError, "tabulated range"):
                profile.at(y)
        for bounds in [(-1, 0), (0, 513), (2, 2), (5, 3), (0, math.nan)]:
            with self.assertRaisesRegex(ValueError, "positive interval"):
                profile.slab(*bounds)

    def test_cf_uses_actual_stations(self):
        low, high = plate._profile(_synthetic()), plate._profile(_synthetic(1120, 25))
        self.assertEqual(plate.cf_at((low, high), 720), low.cf)
        self.assertEqual(plate.cf_at((low, high), 1120), high.cf)
        self.assertAlmostEqual(plate.cf_at((low, high), 820), 0.00455)
        for x in [719, 1121, math.nan]:
            with self.assertRaisesRegex(ValueError, "tabulated range"):
                plate.cf_at((low, high), x)
        with self.assertRaisesRegex(ValueError, "increasing"):
            plate.cf_at((high, low), 820)

    def test_karman_schoenherr_in_tmr_comparison_range(self):
        # Evaluate the quadratic at log10(Re_theta) = 3.75 and 4 by hand.
        self.assertAlmostEqual(1 / plate.karman_schoenherr(10**3.75), 340.362)
        self.assertAlmostEqual(1 / plate.karman_schoenherr(1e4), 379.732)
        for x in [670, 4000, 13000, math.nan]:
            with self.assertRaisesRegex(ValueError, "4000 < Re_theta < 13000"):
                plate.karman_schoenherr(x)

    def test_malformed_profiles(self):
        data = _synthetic()
        lines = data.splitlines()
        for sample, problem in [
            (data.replace(b"H_{12}", b"other"), "integral quantities"),
            (data.replace(b"= 1.5", b"= 1.4"), "shape factor"),
            (data.replace(b"= 256", b"= 250"), "coordinates"),
            (data.replace(lines[23], lines[22]), "coordinates"),
            (data.replace(lines[23], b"0 1 2"), "profile row"),
            (data.replace(b"11 12", b"nan 12", 1), "profile row"),
            (data.replace(lines[23], b""), "complete"),
            (data.replace(b"= 0.005", b"= 0.002"), "freestream"),
        ]:
            with self.assertRaisesRegex(ValueError, problem):
                plate._profile(sample)

    def test_download_reopen_and_detect_changed_header(self):
        data = {"a.prof": _synthetic(), "b.prof": _synthetic(1100, 23)}
        pins = {name: hashlib.sha256(row).hexdigest() for name, row in data.items()}
        with TemporaryDirectory() as root, patch.object(plate, "_DIGEST", pins):
            directory = Path(root) / "profiles"
            with patch.object(
                plate, "urlopen", side_effect=map(io.BytesIO, data.values())
            ):
                profiles = plate.fetch(directory)
            with patch.object(plate, "urlopen", side_effect=AssertionError):
                self.assertEqual(plate.load(directory), profiles)
                with self.assertRaises(FileExistsError):
                    plate.fetch(directory)
                path = directory / "b.prof"
                path.write_bytes(b"% extra header\n" + path.read_bytes())
                with self.assertRaisesRegex(ValueError, r"b\.prof.*SHA-256"):
                    plate.load(directory)
                path.unlink()
                with self.assertRaises(FileNotFoundError):
                    plate.load(directory)

    def test_failed_download_does_not_create_a_partial_reference(self):
        with TemporaryDirectory() as root:
            directory = Path(root) / "profiles"
            with patch.object(plate, "urlopen", return_value=io.BytesIO(b"wrong")):
                with self.assertRaisesRegex(ValueError, "SHA-256"):
                    plate.fetch(directory)
            self.assertFalse(directory.exists())

    def test_reject_table_outside_the_input_directory(self):
        with TemporaryDirectory() as root:
            directory = Path(root) / "profiles"
            directory.mkdir()
            outside = Path(root) / "other"
            outside.write_bytes(_synthetic())
            link = directory / next(iter(plate._DIGEST))
            try:
                link.symlink_to(outside)
            except (OSError, NotImplementedError) as error:
                self.skipTest(str(error))
            with self.assertRaisesRegex(ValueError, "within the directory"):
                plate.load(directory)


if __name__ == "__main__":
    unittest.main()
