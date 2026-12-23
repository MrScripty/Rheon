"""Offline checks with synthetic TMR-shaped tables only."""

import hashlib
import io
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import call, patch

import backstep_reference as ref


def _tables():
    cf = ['variables="x","cf","error"']
    for i in range(20):
        x = i - 2.75
        cf.append(f"{x} {-0.0017 if 1 < x < 7 else 0.0017} 0.0003")
    cp = ['variables="x","cp","cp_orig"', 'zone,t="bottom wall"']
    cp.extend(f"{i + 5.5} 0.1000 0.2141" for i in range(32))
    cp += ["37.5 0.0000 0.1141", 'zone,t="top wall"']
    cp.extend(f"{i + 5.5} -0.0100 0.1041" for i in range(19))
    profiles = ['variables="ID","y","u","v","uu","vv","uv","uuu","uvv","vuu","vvv"']
    for x in [-4, 1, 4, 6, 10]:
        profiles.append(f'zone,t="exp, x/H={x}"')
        for i in range(13 if x == -4 else 2, 30):
            u = -0.25 if x == 4 and i == 2 else 0.75
            profiles.append(f"{i} {i / 10} {u} -0.03 5 4 -3 2 -1 6 -7")
    return {
        "cf.exp.dat": "\n".join(cf).encode("ascii"),
        "cp.expnew.dat": "\n".join(cp).encode("ascii"),
        "profiles.exp.dat": "\n".join(profiles).encode("ascii"),
    }


class BackstepReferenceTests(unittest.TestCase):
    def setUp(self):
        self.files = _tables()
        self.pins = {n: hashlib.sha256(d).hexdigest() for n, d in self.files.items()}

    def test_signed_measurements_and_scaled_fluctuations(self):
        data = ref._parse(self.files)
        self.assertEqual(data.friction[4], ref.Friction(1.25, -0.0017, 0.0003))
        # Keep equal x on different walls and repeated values at distinct taps.
        self.assertEqual(data.bottom[0], ref.Pressure(5.5, 0.1, 0.2141))
        self.assertEqual(data.bottom[1], ref.Pressure(6.5, 0.1, 0.2141))
        self.assertEqual(data.top[0], ref.Pressure(5.5, -0.01, 0.1041))
        self.assertEqual(data.bottom[-1].cp, 0)
        self.assertEqual(
            {x: len(p) for x, p in data.profiles.items()},
            {-4: 17, 1: 28, 4: 28, 6: 28, 10: 28},
        )
        self.assertEqual(data.profiles[-4][0].y, 1.3)
        p = data.profiles[4][0]
        self.assertEqual((p.y, p.u, p.v), (0.2, -0.25, -0.03))
        self.assertEqual((p.uu, p.vv, p.uv), (0.005, 0.004, -0.003))
        self.assertEqual(
            (p.uuu, p.uvv, p.vuu, p.vvv), (0.0002, -0.0001, 0.0006, -0.0007)
        )

    def test_friction_requires_order_signed_crossing_and_uncertainties(self):
        data = self.files["cf.exp.dat"]
        for bad, message in [
            (data.replace(b'"error"', b'"cf"'), "Expected TMR columns"),
            (data.replace(b"-2.75 ", b"-1.75 "), "station order"),
            (data.replace(b"0.0003", b"0", 1), "uncertainty"),
            (data.replace(b"6.25 -0.0017", b"6.25 0.0017"), "bracket"),
            (data.replace(b"0.0003", b"nan", 1), "Nonfinite"),
            (data.rsplit(b"\n", 1)[0], "Expected 3 TMR fields"),
            (data + b"\n20 0 0", "extra TMR rows"),
        ]:
            with (
                self.subTest(message=message),
                self.assertRaisesRegex(ValueError, message),
            ):
                ref._friction(bad)

    def test_pressure_requires_two_zones_with_common_shift(self):
        data = self.files["cp.expnew.dat"]
        for old, new, message in [
            (b"bottom wall", b"top wall", "bottom wall Cp zone"),
            (b"top wall", b"bottom wall", "top wall Cp zone"),
            (b"5.5 -", b"6.5 -", "Non-increasing top"),
            (b"0.1041", b"0.1042", "top wall Cp shift"),
            (b"37.5", b"37.6", "bottom wall Cp datum"),
        ]:
            with (
                self.subTest(message=message),
                self.assertRaisesRegex(ValueError, message),
            ):
                ref._pressures(data.replace(old, new, 1))

    def test_profile_ids_coordinates_and_covariance(self):
        data = self.files["profiles.exp.dat"]
        for old, new, message in [
            (b"x/H=4", b"x/H=6", "Expected profile at x/H=4"),
            (b"13 1.3", b"12 1.3", "profile ID"),
            (b"13 1.3", b"13 0.3", "y/H at x/H=-4"),
            (b"14 1.4", b"14 1.3", "y/H at x/H=-4"),
            (b"5 4 -3", b"5 -4 -3", "covariance"),
            (b"5 4 -3", b"5 4 6", "covariance"),
            (b"2 -1 6 -7", b"2 -1 6", "Expected 11 TMR fields"),
        ]:
            with (
                self.subTest(message=message),
                self.assertRaisesRegex(ValueError, message),
            ):
                ref._profiles(data.replace(old, new, 1))

    def test_fetch_reopen_offline_and_detect_changes(self):
        with TemporaryDirectory() as parent, patch.object(ref, "_DIGEST", self.pins):
            target = Path(parent) / "tmr"
            with patch.object(
                ref, "urlopen", side_effect=map(io.BytesIO, self.files.values())
            ) as get:
                result = ref.fetch(target)
                base = "https://tmbwg.github.io/turbmodels/Backstep_validation/"
                self.assertEqual(
                    get.call_args_list,
                    [call(base + name, timeout=30) for name in self.files],
                )
            with patch.object(ref, "urlopen", side_effect=AssertionError):
                self.assertEqual(ref.load(target), result)
                with self.assertRaises(FileExistsError):
                    ref.fetch(target)
                for name, data in self.files.items():
                    (target / name).write_bytes(b"# edited\n" + data)
                    with self.assertRaisesRegex(ValueError, name + ".*SHA-256"):
                        ref.load(target)
                    (target / name).write_bytes(data)
                (target / "profiles.exp.dat").unlink()
                with self.assertRaises(FileNotFoundError):
                    ref.load(target)

    def test_failed_third_download_leaves_no_partial_tables(self):
        with TemporaryDirectory() as parent, patch.object(ref, "_DIGEST", self.pins):
            target = Path(parent) / "tmr"
            inputs = list(self.files.values())
            inputs[-1] = b"changed"
            with patch.object(ref, "urlopen", side_effect=map(io.BytesIO, inputs)):
                with self.assertRaisesRegex(ValueError, "profiles.*SHA-256"):
                    ref.fetch(target)
            self.assertFalse(target.exists())

    def test_reject_resolved_path_outside_directory(self):
        with TemporaryDirectory() as parent, patch.object(ref, "_DIGEST", self.pins):
            target = Path(parent) / "tmr"
            target.mkdir()
            for name, data in self.files.items():
                (target / name).write_bytes(data)
            path = target / "cf.exp.dat"
            outside = path.rename(Path(parent) / "tmr-other")
            try:
                path.symlink_to(outside)
            except (OSError, NotImplementedError) as exc:
                self.skipTest(str(exc))
            with self.assertRaisesRegex(ValueError, "within the directory"):
                ref.load(target)


if __name__ == "__main__":
    unittest.main()
