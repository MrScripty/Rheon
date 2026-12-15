"""Exercise LM180 decoding and interpolation without a network or bundled DNS files."""

import hashlib
import io
import math
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import channel_dns as dns


def profiles():
    # Distinct affine velocity and covariance columns on a graded mesh.
    mean = [b"% synthetic mean\n"]
    stress = [b"% synthetic stress\n"]
    for i in range(96):
        y = 0.994 * (i / 95) ** 2
        xy = f"{y} {182.088 * y}"
        mean.append(f"{xy} {19 * y} 11 12 13\n".encode())
        stress.append(f"{xy} {6 * y} {2 * y} {4 * y} {-y} 0 0 {6 * y}\n".encode())
    return b"".join(mean), b"".join(stress)


class ChannelDNSTests(unittest.TestCase):
    def setUp(self):
        temporary = TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.folder = Path(temporary.name) / "profiles"
        self.mean, self.stress = profiles()

    def test_linear_interpolation_and_column_order(self):
        profile = dns._profile(self.mean, self.stress)
        self.assertEqual(profile.re_tau, 182.088)
        self.assertAlmostEqual(profile.bulk_plus, 15.690975649174892)
        sample = profile.at(0.375)
        expected = (7.125, 2.25, 0.75, 1.5, -0.375)
        for field, value in zip(("u", "uu", "vv", "ww", "uv"), expected, strict=True):
            self.assertAlmostEqual(getattr(sample, field), value)

    def test_wall_and_missing_centre_by_symmetry(self):
        profile = dns._profile(self.mean, self.stress)
        self.assertEqual(profile.at(0), (0.0,) * 5)
        self.assertEqual(profile.at(1).uv, 0.0)
        self.assertEqual(profile.at(1)[:4], profile.at(0.994)[:4])
        self.assertAlmostEqual(profile.at(0.997).uv, -0.497)
        for y in (-1e-9, 1.001, math.nan, math.inf):
            with self.assertRaises(ValueError):
                profile.at(y)

    def test_reject_inconsistent_columns_and_coordinates(self):
        rows = self.stress.splitlines(keepends=True)
        for record in (
            b"".join(rows[:-1]),
            self.stress.replace(b"0.0 0.0", b"0.0 1.0", 1),
            self.stress.replace(b"-0.0", b"nan", 1),
            self.stress.replace(b"0 0 0.0\n", b"0 0 1.0\n", 1),
        ):
            with self.assertRaises(ValueError):
                dns._profile(self.mean, record)

    def test_bad_download_leaves_no_reference(self):
        with patch.object(dns, "urlopen", return_value=io.BytesIO(self.mean)):
            with self.assertRaisesRegex(ValueError, "SHA-256"):
                dns.fetch(self.folder)
        self.assertFalse(self.folder.exists())

    def test_load_is_offline_and_verifies_both_files(self):
        digest = {
            dns._MEAN: hashlib.sha256(self.mean).hexdigest(),
            dns._STRESS: hashlib.sha256(self.stress).hexdigest(),
        }
        with patch.dict(dns._DIGEST, digest):
            with patch.object(
                dns,
                "urlopen",
                side_effect=[io.BytesIO(self.mean), io.BytesIO(self.stress)],
            ):
                result = dns.fetch(self.folder)
            with patch.object(dns, "urlopen", side_effect=AssertionError):
                self.assertEqual(result, dns.load(self.folder))
                with self.assertRaises(FileExistsError):
                    dns.fetch(self.folder)
                for name in digest:
                    path = self.folder / name
                    original = path.read_bytes()
                    path.write_bytes(b"% changed header\n" + original)
                    with self.assertRaisesRegex(ValueError, "SHA-256"):
                        dns.load(self.folder)
                    path.write_bytes(original)


if __name__ == "__main__":
    unittest.main()
