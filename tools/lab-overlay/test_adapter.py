"""Exercise staging boundaries, recorded fractions and optional compiled capture."""

import csv
import os
from pathlib import Path
import struct
import subprocess
import tempfile
import unittest

import numpy as np

from qualification import measure
from run import stage


class Scratch(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)


class Staging(Scratch):
    def test_edits_stay_in_the_copy_and_links_are_refused(self):
        lab = self.root / "lab"
        lab.mkdir()
        original = lab / "input"
        original.write_text("old\n")
        dest = self.root / "stage"
        patch = self.root / "change.patch"
        patch.write_text("--- a/input\n+++ b/input\n@@ -1 +1 @@\n-old\n+new\n")
        stage(lab, dest, ["input"], [patch])
        self.assertEqual((dest / "input").read_text(), "new\n")
        self.assertEqual(original.read_text(), "old\n")
        link = lab / "link"
        link.symlink_to(original)
        with self.assertRaisesRegex(ValueError, "regular Lab source"):
            stage(lab, self.root / "other", ["link"], [])
        self.assertFalse((self.root / "other").exists())


class Diagnostics(Scratch):
    def test_both_headers_preserve_fractions_and_exclude_solids(self):
        for moving in (True, False):
            with self.subTest(moving=moving):
                name = "moving" if moving else "fixed"
                with (self.root / f"{name}.bin").open("xb") as out:
                    out.write(bytes((0, 1, 0, 0)))
                    for i in range(71):
                        out.write(struct.pack("<d", i / 10))
                        if moving:
                            out.write(struct.pack("<d", i / 100))
                        out.write(struct.pack("<4f", 0.5, 0.0, 1.0, 1e-7))
                        out.write(bytes(4 * (3 * 4 + 2 + 2 + 4)))
                grid = (2, 2, 1, 1)
                result = measure(self.root, name, grid, moving)
                self.assertEqual(result["final_mixed_share"], 1 / 3)
                self.assertAlmostEqual(result["final_water_m3"], 1.5000001)
                with (self.root / f"{name}.interface.csv").open() as f:
                    rows = list(csv.DictReader(f))
                self.assertEqual(len(rows), 71)
                self.assertEqual(rows[-1]["dry_cells"], "0")
                self.assertAlmostEqual(float(rows[-1]["traces_m3"]), 1e-7, places=10)
                with self.assertRaisesRegex(ValueError, "size"):
                    measure(self.root, name, grid, not moving)


@unittest.skipUnless(os.environ.get("RHEON_LAB_RECORDERS"), "supply --recorders output")
class Recorder(Scratch):
    def capture(self, name, kinds, mask, fractions, flag=True):
        exe = Path(os.environ["RHEON_LAB_RECORDERS"]) / "capture-interactions"
        source = self.root / f"{name}.initial"
        output = self.root / f"{name}.bin"
        source.write_bytes(bytes(mask) + fractions)
        command = [exe, kinds, "4", "4", "4", "4", source, output]
        if flag:
            command.append("--liquid-f64")
        return subprocess.run(command, text=True, capture_output=True), output

    def test_invalid_input_is_refused_before_publication(self):
        mask = np.zeros(64, "u1")
        mask[21] = 1
        for name, kind, idx, value, flag in (
            ("wet-solid", "mask", 21, 0.01, True),
            ("negative", "mask", 1, -0.1, True),
            ("excess", "mask", 1, 1.01, True),
            ("nan", "mask", 1, float("nan"), True),
            ("unknown", "dammm", 1, 0, True),
            ("missing-blade", "blade", 1, 0, True),
            ("short", "mask", 1, 0, True),
            ("mask", "mask", 1, 0, True),
            ("nonbinary", "mask", 1, 2, False),
            ("overlap", "mask", 21, 1, False),
        ):
            with self.subTest(name=name):
                f = np.zeros(64, "<f8" if flag else "u1")
                f[idx] = value
                solid = mask.copy()
                if name == "mask":
                    solid[21] = 2
                if name == "missing-blade":
                    solid[21] = 0
                data = f.tobytes()
                result, out = self.capture(
                    name, kind, solid, data[1:] if name == "short" else data, flag
                )
                self.assertNotEqual(result.returncode, 0)
                self.assertNotIn("panicked", result.stderr)
                self.assertFalse(out.exists())

    def test_partial_fill_roundtrips_and_never_replaces_a_recording(self):
        mask = np.zeros(64, "u1")
        mask[21] = 1
        water = np.zeros((4, 4, 4), "<f8")
        water[:, 0] = 0.125
        result, path = self.capture("tank", "mask", mask, water.tobytes())
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(len(result.stdout.splitlines()), 72)
        raw = path.read_bytes()
        self.assertEqual(raw[:64], bytes(mask))
        np.testing.assert_array_equal(
            np.frombuffer(raw, "<f4", count=64, offset=72), water.ravel()
        )
        other, same = self.capture("tank", "mask", mask, (water * 2).tobytes())
        self.assertNotEqual(other.returncode, 0)
        self.assertEqual(same.read_bytes(), raw)
