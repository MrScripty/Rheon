"""Offline CFL3D checks using synthetic values and the published table shapes."""

import hashlib
import io
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import call, patch

import backstep_cfl3d as cfl


def tables():
    cf = ['variables="x","cf"']
    cp = ["# shifted", 'variables="x","cp"']
    for lo, hi, n in [(-130, -4, 256), (-4, 0, 96), (0, 8, 384), (8, 50, 128)]:
        cp.append(f"{lo} -0.25")
        for i in range(1, n):
            x = lo + (hi - lo) * i / n
            cf.append(f"{x} {-0.001 if 1 < x < 6 else 0.002}")
            cp.append(f"{x} -0.1")
        cp.append(f"{hi} 0.15")

    u = ['VARIABLES = "x/H","y/H","u/Uref"']
    uv = ['''VARIABLES = "x/H","y/H","u'v'/(Uref^2)"''', 'ZONE T="x/H=approx -4"']
    uv.extend(f"-3.953960419 {1 + (i + 0.5) / 32} -1.5" for i in range(256))
    u.append('ZONE T="x/H=-4"')
    u.extend(f"-4 {1 + i / 32} 0.004" for i in range(257))
    for x in (1, 4, 6, 10):
        u.append(f'ZONE T="x/H={x}"')
        uv.append(f'ZONE T="x/H={x}"')
        for j in range(449):
            y = 9 * j / 448
            u.append(f"{x} {y} {-0.125 if 0 < y < 1 else 0}")
            uv.append(f"{x} {y} {-7.5 if y < 1 else 1.25}")
    return {
        name: "\n".join(lines).encode("ascii")
        for name, lines in [(cfl._CF, cf), (cfl._CP, cp), (cfl._U, u), (cfl._UV, uv)]
    }


class Cfl3dTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.files = tables()
        cls.pins = {
            name: hashlib.sha256(data).hexdigest() for name, data in cls.files.items()
        }

    def test_keep_both_pressure_values_and_no_friction_at_joins(self):
        result = cfl._parse(self.files)
        self.assertEqual((len(result.cf), len(result.cp)), (860, 868))
        for x in (-4, 0, 8):
            self.assertEqual([v for s, v in result.cp if s == x], [0.15, -0.25])
            self.assertFalse(any(s == x for s, _ in result.cf))
        self.assertIn((4, -0.001), result.cf)

    def test_distinct_upstream_meshes_and_normalized_signed_stress(self):
        result = cfl._parse(self.files)
        self.assertEqual(tuple(result.u), (-4, 1, 4, 6, 10))
        self.assertEqual(tuple(result.uv), tuple(result.u))
        self.assertEqual(cfl.UV_UPSTREAM_X, -3.953960419)
        self.assertEqual(result.u[-4][0], (1, 0.004))
        self.assertEqual(result.u[-4][-1], (9, 0.004))
        self.assertEqual(result.uv[-4][0], (1 + 1 / 64, -0.0015))
        self.assertEqual(result.uv[-4][-1][0], 9 - 1 / 64)
        self.assertEqual(result.u[4][1][1], -0.125)
        self.assertEqual(result.uv[4][1][1], -0.0075)
        self.assertEqual(result.uv[4][200][1], 0.00125)

    def test_bad_station_order_headers_and_missing_rows(self):
        for name, old, new, message in (
            (cfl._CP, b"\n0 -0.25", b"\n1 -0.25", "Cp endpoints"),
            (cfl._CP, b"\n0 -0.25", b"\n0 0\n0 -0.25", "Cp endpoints"),
            (cfl._CF, b"4.0 -0.001", b"3.0 -0.001", "Cf stations"),
            (cfl._CF, b"0.002", b"nan", "finite"),
            (cfl._U, b"u/Uref", b"v/Uref", "header"),
            (cfl._U, b"x/H=6", b"x/H=7", "station"),
            (cfl._U, b"-4 1.03125", b"-4 1.0", "y/H"),
            (cfl._UV, b"-3.953960419", b"-4", "x/H"),
            (cfl._UV, b"1.015625", b"1.0", "y/H"),
            (cfl._UV, b"1.25", b"", "finite"),
            (cfl._UV, b"\n10 9.0 1.25", b"", "finite"),
            (cfl._UV, b"\n10 9.0 1.25", b"\n10 9.0 1.25\n10 9.0 1", "trailing"),
        ):
            changed = self.files[name].replace(old, new, 1)
            with self.subTest(old=old), self.assertRaisesRegex(ValueError, message):
                cfl._parse(self.files | {name: changed})

    def test_download_verify_then_reopen_offline(self):
        with TemporaryDirectory() as parent, patch.object(cfl, "_DIGEST", self.pins):
            target = Path(parent) / "cfl"
            with patch.object(
                cfl, "urlopen", side_effect=map(io.BytesIO, self.files.values())
            ) as get:
                result = cfl.fetch(target)
                url = "https://tmbwg.github.io/turbmodels/Backstep_validation/"
                self.assertEqual(
                    get.call_args_list,
                    [call(url + name, timeout=30) for name in self.files],
                )
            with patch.object(cfl, "urlopen", side_effect=AssertionError):
                self.assertEqual(cfl.load(target), result)
                with self.assertRaises(FileExistsError):
                    cfl.fetch(target)
                (target / cfl._U).write_bytes(b"edited")
                with self.assertRaisesRegex(ValueError, "vel.*SHA-256"):
                    cfl.load(target)

    def test_changed_last_file_creates_no_cache(self):
        downloads = self.files | {cfl._UV: b"corrupt"}
        with (
            TemporaryDirectory() as parent,
            patch.object(cfl, "_DIGEST", self.pins),
            patch.object(
                cfl, "urlopen", side_effect=map(io.BytesIO, downloads.values())
            ),
        ):
            target = Path(parent) / "cfl"
            with self.assertRaisesRegex(ValueError, "uv.*SHA-256"):
                cfl.fetch(target)
            self.assertFalse(target.exists())


if __name__ == "__main__":
    unittest.main()
