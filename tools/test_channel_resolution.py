"""Tests of 3D filtered moments, volume balances and near-wall contributions."""

import csv
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import channel_compare as cc
import channel_resolution as cr
from test_channel_compare import history
from test_channel_flux import reference


def filtered(*, identity=False, full=True):
    rows = history(bulk=True, full=full)
    for r in rows:
        if identity:
            r.update(filter_nx=16, filter_ny=8, filter_nz=8)
            r.update({"box_" + k: r[k] for k in cc._MOMENTS})
            continue
        # Equal and opposite streamwise deviations in consecutive layers.
        # Pooling adds 1 to variance. Genuine averaging removes the layer
        # shift plus 1 of the local variance. Retain the signed covariance.
        base = r["u"]
        delta = (-1) ** r["j"]
        r.update(filter_nx=8, filter_ny=4, filter_nz=2)
        r.update({"box_" + k: r[k] for k in cc._MOMENTS})
        r["box_uu"] -= 1
        r["u"] += delta
        r["uu"] += 2 * delta * base + 1
        r["uv"] += delta * r["v"]
    return rows


class ResolutionTests(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)

    def write(self, rows, name="a"):
        path = self.folder / (name + ".csv")
        with path.open("w", newline="") as dest:
            w = csv.DictWriter(dest, fieldnames=rows[0].keys())
            w.writeheader()
            w.writerows(rows)
        return path

    def test_time_centering_pooling_and_reflection(self):
        run = cc.read(self.write(filtered()))
        self.assertEqual(len(run.filtered), 3)
        self.assertEqual(len(run.filtered[0]), 4)
        sample = cr.analyse(run, reference(), 0, 1.5)
        self.assertEqual(len(sample["boxes"]), 2)
        for b in sample["boxes"]:
            self.assertEqual(b["native_uu"], 4)
            self.assertEqual(b["pooled_uu"], 5)
            self.assertEqual(b["uu"], 3)
            self.assertEqual(b["mean_gradient_uu"], 1)
            self.assertEqual(b["loss_uu"], 2)
            self.assertEqual(b["uv"], -1)
            self.assertAlmostEqual(b["loss_uv"], 0)
            # Changing block mean is fluctuation energy within the full selection.
            self.assertAlmostEqual(b["ww"], 2 + 2 / 3)

    def test_identity_has_no_losses_and_zero_error_has_no_share(self):
        run = cc.read(self.write(filtered(identity=True)))
        s = cr.analyse(run, reference(), 0, 1)
        for p, q in zip(s["native"], s["boxes"], strict=True):
            self.assertEqual(p["uu"], q["uu"])
            self.assertEqual(q["loss_uu"], 0)
        self.assertIsNone(s["near_uu_pct"])
        rows = [{"uu": 1, "slab_uu": 0}] * 3
        self.assertEqual(cr._near(rows, "uu"), 12.5)

    def test_reject_bad_geometry_and_corrupt_moments(self):
        for key, value in [
            ("filter_ny", 3),
            ("filter_nz", 0),
            ("filter_nx", 5),
            ("box_u", 0),
            ("box_uu", 101),
            ("box_uv", 0),
            ("box_ww", float("nan")),
        ]:
            with self.subTest(key=key):
                rows = filtered()
                for r in rows:
                    r[key] = value
                with self.assertRaises(ValueError):
                    cc.read(self.write(rows))
        rows = filtered()
        rows[1]["box_uu"] -= 0.5
        with self.assertRaisesRegex(ValueError, "repeated"):
            cc.read(self.write(rows))
        rows = filtered(identity=True)
        for r in rows:
            r["box_uu"] -= 0.25
        with self.assertRaisesRegex(ValueError, "box uu"):
            cc.read(self.write(rows))

    def test_partial_filter_coverage_retains_native_comparisons(self):
        a = self.write(filtered(), "a<")
        b = self.write(history(bulk=True, full=True), "b")
        out = self.folder / "report"
        cr.report([a, b], reference(), out, [(0, 1), (0, 1.5)])
        html = (out / "index.html").read_text()
        self.assertNotIn('"name":"a<"', html)
        cases = json.JSONDecoder().raw_decode(html, html.index('[{"name":'))[0]
        self.assertTrue(cases[0]["windows"][1]["boxes"])
        self.assertEqual(cases[1]["windows"][1]["boxes"], [])
        with (out / "pairs.csv").open() as src:
            rows = list(csv.DictReader(src))
        self.assertEqual(len(rows), 2)
        self.assertIn("native_uu_rms", rows[0])
        self.assertNotIn("boxes_uu_rms", rows[0])

    def test_reject_unmatched_reference_or_window(self):
        a = self.write(filtered())
        b = self.write(filtered(full=False), "b")
        for paths, windows in [
            ([a, b], [(0, 1)]),
            ([a, a], [(0, 1)]),
            ([a], [(0, 1), (0, 1)]),
            ([a], [(2, 3)]),
            ([a], [(0, 1), (0, 2)]),
            ([a], [(0.25, 1.5)]),
            ([a], [(1, 0.5)]),
        ]:
            with self.assertRaises(ValueError):
                cr.report(paths, reference(), self.folder / "err", windows)

    def test_never_overwrite_input_table(self):
        path = self.write(filtered(), "summary")
        original = path.read_bytes()
        with self.assertRaisesRegex(ValueError, "overwrite"):
            cr.report([path], reference(), self.folder, [(0, 1)])
        self.assertEqual(original, path.read_bytes())


if __name__ == "__main__":
    unittest.main()
