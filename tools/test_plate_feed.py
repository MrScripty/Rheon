"""Offline inlet checks with piecewise linear profiles integrable by hand."""

import csv
import hashlib
import io
import math
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import call, patch

import plate_feed as feed


def _tables():
    velocity = [
        r"% Re_{\theta} = 677.452",
        r"% Re_{\delta^*} = 1016.178",
        r"% Re_{\tau} = 256",
        "% H_{12} = 1.5",
        "% c_f = 0.125",
    ]
    budget = ["KTH budget header"] * 15
    for y in range(513):
        # U+ ramps to 4 at y+=2. k+ ramps to 7 and epsilon+ falls from
        # 4 to 2 at y+=1. Only V+ varies beyond the second knot.
        xy = f"{y / 256} {y}"
        rms = "1 2 3" if y else "0 0 0"
        velocity.append(
            f"{xy} {min(2 * y, 4)} {rms} 0 0 0 0 0 0 0 {min(y, 8) / 10} 0 0 0"
        )
        budget.append(f"{xy} 0 0 {-2 if y else -4} 0 0 0 0")
    return {
        "vel_0670_dns.prof": "\n".join(velocity).encode("ascii"),
        "bud_0670_dns_k.prof": "\n".join(budget).encode("ascii"),
    }


class PlateFeedTests(unittest.TestCase):
    def setUp(self):
        self.files = _tables()
        self.pins = {n: hashlib.sha256(d).hexdigest() for n, d in self.files.items()}

    def test_slab_means_face_velocity_and_destruction(self):
        station = feed._station(self.files)
        # u_tau=1/4, nu=1/16. Faces in wall units at 0, 1.5, 3, 4.5, 6.
        rows = feed.profile(station, 4, 1.5, 16)
        self.assertEqual([r[:4] for r in rows], [(4, 1.5, 16, j) for j in range(4)])
        self.assertAlmostEqual(rows[0][4], 3 / 8)
        self.assertAlmostEqual(rows[1][4], 23 / 24)
        self.assertEqual(rows[2][4], 1)
        self.assertAlmostEqual(rows[0][5], 0.0375)
        self.assertAlmostEqual(rows[3][5], 0.15)
        # In [0,1.5], k+ has area 7, epsilon+ area 4. Average each
        # before converting to omega. Pointwise omega diverges at y+=0.
        self.assertAlmostEqual(rows[0][6], 7 / 24)
        self.assertAlmostEqual(rows[0][7], 400 / 63)
        self.assertAlmostEqual(rows[1][6], 7 / 16)
        self.assertAlmostEqual(0.09 * rows[1][6] * rows[1][7], 1 / 8)
        # Keep y+ fixed and halve viscosity. Only omega doubles.
        for base, scaled in zip(rows, feed.profile(station, 4, 0.75, 32), strict=True):
            self.assertEqual(base[4:7], scaled[4:7])
            self.assertAlmostEqual(2 * base[7], scaled[7])

    def test_grid_and_coverage(self):
        station = feed._station(self.files)
        for grid in [
            (3, 1, 16),
            (257, 1, 16),
            (4, math.nan, 16),
            (4, 1, 0),
            (4, 1, math.inf),
        ]:
            with self.assertRaisesRegex(ValueError, "Expected 4 <= NY"):
                feed.profile(station, *grid)
        self.assertEqual(len(feed.profile(station, 256, 128, 16)), 256)
        with self.assertRaisesRegex(ValueError, "outside the DNS profile"):
            feed.profile(station, 256, 129, 16)

    def test_budget_must_match_velocity_coordinates_and_sign(self):
        data = self.files[feed._BUDGET]
        for bad, message in [
            (data.replace(b"0.0 0 ", b"0.0 1 ", 1), "matching KTH"),
            (data.replace(b"-4", b"4", 1), "dissipation"),
            (data.replace(b"-4", b"nan", 1), "matching KTH"),
        ]:
            with self.assertRaisesRegex(ValueError, message):
                feed._station({**self.files, feed._BUDGET: bad})

    def test_bad_arguments_produce_no_csv_and_do_not_fetch(self):
        with TemporaryDirectory() as parent, patch.object(feed, "_DIGEST", self.pins):
            for name, data in self.files.items():
                (Path(parent) / name).write_bytes(data)
            for args, diagnostic in [
                ([parent, "4", "1.5"], "Expected DIRECTORY NY HEIGHT RE_L"),
                (["--fetch", parent, "4"], "--fetch takes only a new directory"),
                ([parent, "4", "129", "16"], "Plate height outside the DNS profile"),
            ]:
                with (
                    self.subTest(args=args),
                    patch.object(feed, "urlopen", side_effect=AssertionError),
                    patch("sys.argv", ["plate_feed.py", *args]),
                    patch("sys.stdout", new_callable=io.StringIO) as out,
                    patch("sys.stderr", new_callable=io.StringIO) as err,
                ):
                    with self.assertRaises(SystemExit) as failure:
                        feed.main()
                    self.assertEqual(failure.exception.code, 2)
                    self.assertIn(diagnostic, err.getvalue())
                    self.assertEqual(out.getvalue(), "")

    def test_fetch_only_inlet_then_generate_offline_csv(self):
        with TemporaryDirectory() as parent, patch.object(feed, "_DIGEST", self.pins):
            path = Path(parent) / "tables"
            with patch.object(
                feed, "urlopen", side_effect=map(io.BytesIO, self.files.values())
            ) as get:
                with patch("sys.argv", ["plate_feed.py", "--fetch", str(path)]):
                    feed.main()
                self.assertEqual(
                    get.call_args_list,
                    [
                        call(
                            "https://www.mech.kth.se/~pschlatt/DATA/" + name, timeout=30
                        )
                        for name in self.files
                    ],
                )
            with patch.object(feed, "urlopen", side_effect=AssertionError):
                with self.assertRaises(FileExistsError):
                    feed.fetch(path)
                with (
                    patch("sys.argv", ["plate_feed.py", str(path), "4", "1.5", "16"]),
                    patch("sys.stdout", new_callable=io.StringIO) as out,
                ):
                    feed.main()
                header, *rows = csv.reader(out.getvalue().splitlines())
                self.assertEqual(header, "ny,height,re_l,j,u,v_high,k,omega".split(","))
                self.assertEqual(len(rows), 4)
                self.assertEqual([r[3] for r in rows], ["0", "1", "2", "3"])
                self.assertAlmostEqual(float(rows[0][7]), 400 / 63)
                for name, data in self.files.items():
                    (path / name).write_bytes(data + b"\n")
                    with self.assertRaisesRegex(ValueError, name + ".*SHA-256"):
                        feed.load(path)
                    (path / name).write_bytes(data)

    def test_incomplete_or_untrusted_source(self):
        with TemporaryDirectory() as parent, patch.object(feed, "_DIGEST", self.pins):
            path = Path(parent) / "tables"
            sources = [io.BytesIO(self.files[feed._VELOCITY]), io.BytesIO(b"wrong")]
            with patch.object(feed, "urlopen", side_effect=sources):
                with self.assertRaisesRegex(ValueError, "bud_0670.*SHA-256"):
                    feed.fetch(path)
            self.assertFalse(path.exists())
            path.mkdir()
            (path / feed._VELOCITY).write_bytes(self.files[feed._VELOCITY])
            with self.assertRaises(FileNotFoundError):
                feed.load(path)
            outside = path.parent / "tables-other"
            outside.write_bytes(self.files[feed._BUDGET])
            try:
                (path / feed._BUDGET).symlink_to(outside)
            except (OSError, NotImplementedError) as exc:
                self.skipTest(str(exc))
            with self.assertRaisesRegex(ValueError, "within the directory"):
                feed.load(path)


if __name__ == "__main__":
    unittest.main()
