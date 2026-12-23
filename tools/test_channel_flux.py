"""Independent algebraic transport checks with unequal wall forces and drift."""

import csv
import json
import math
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
import channel_compare as cc
import channel_flux
from test_channel_compare import history, reference as synthetic


def reference():
    ref = synthetic()
    ref.y = (0.0, 1.0)
    return ref


def resident_rows(bulk=False):
    # Intervals of 1/2 second. A uniform acceleration of 0.5 m/s² plus
    # a redistribution (+0.25 near walls and -0.25 at centre) gives
    # a kink in the total flux. The two wall loads are 0.375 and 0.625.
    rows = history(wale=True, bulk=bulk)
    for row in rows:
        j = row["j"]
        accel = 0.25 if j in (0, 1, 6, 7) else -0.25
        integrated = [0, 1, 2, 1, 0, -1, -2, -1][j]
        wall = (row["low_pa"] + row["high_pa"]) / 2
        flux = row["low_pa"] - j * wall / 4 + integrated / 16
        adv = (4 - j) / 64 if j else 0
        model = -adv / 2
        row.update(
            backend="cuda-fft",
            tile_seed=1,
            layer_start=row["bulk_start"] + row["start_s"] * accel,
            layer_end=row["bulk_end"] + row["end_s"] * accel,
            molecular_pa=flux - adv - model,
            modeled_pa=model,
            advective_pa=adv,
            pressure_delta=0.0,
            max_layer_defect=1e-14,
            max_residual_l2=1e-13,
            max_work_defect_j=1e-14,
            device_bytes=200000,
        )
    return rows


class FluxTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.path = Path(tmp.name) / "case.csv"

    def write(self, rows):
        with self.path.open("w", newline="", encoding="utf-8") as out:
            w = csv.DictWriter(out, fieldnames=list(rows[0]))
            w.writeheader()
            w.writerows(rows)

    def test_fold_at_interfaces_includes_storage_and_high_wall(self):
        self.write(resident_rows())
        result = channel_flux.analyse(cc.read(self.path), reference(), 0.0, 1.0)
        p = result["layers"]
        self.assertEqual([v["y"] for v in p], [0, 0.25, 0.5, 0.75, 1])
        self.assertEqual([v["total_pa"] for v in p], [0.5, 0.4375, 0.375, 0.1875, 0.0])
        self.assertEqual(p[2]["advective_pa"], 0.03125)
        self.assertEqual(p[2]["modeled_pa"], -0.015625)
        s = result["summary"]
        self.assertEqual(s["max_flux_defect_pa"], 0)
        self.assertEqual(s["max_linear_gap_pa"], 0.125)
        self.assertAlmostEqual(s["integral_total"], 0.625)
        self.assertAlmostEqual(
            s["integral_total"],
            sum(s["integral_" + k] for k in ("modeled", "molecular", "advective")),
        )

    def test_global_balance_alone_cannot_hide_a_wrong_interior_flux(self):
        for col in (
            "modeled_pa",
            "molecular_pa",
            "advective_pa",
            "layer_end",
            "layer_start",
            "pressure_delta",
        ):
            with self.subTest(col=col):
                rows = resident_rows()
                rows[2][col] += 0.125
                rows[3][col] -= 0.125
                self.write(rows)
                with self.assertRaises(ValueError):
                    cc.read(self.path)

    def test_reject_invalid_checks_and_missing_ledger(self):
        for col, value in (
            ("device_bytes", 0),
            ("max_layer_defect", -1),
            ("tile_seed", 2),
            ("backend", "cuda-mg"),
            ("advective_pa", 0.25),
            ("pressure_delta", math.nan),
        ):
            rows = resident_rows()
            for r in rows:
                r[col] = value
            self.write(rows)
            with self.assertRaises(ValueError):
                cc.read(self.path)
        rows = history()
        for r in rows:
            r["backend"] = "cuda-fft"
        self.write(rows)
        with self.assertRaises(ValueError):
            cc.read(self.path)
        self.write(history())
        with self.assertRaises(ValueError):
            channel_flux.analyse(cc.read(self.path), reference(), 0.0, 1.0)

    def test_paired_exports_share_exactly_the_selected_samples(self):
        self.write(resident_rows())
        out = self.path.parent / "view"
        with self.assertRaisesRegex(ValueError, "fixed flow"):
            channel_flux.report([self.path], reference(), out, start=0.5, end=1.5)
        self.write(resident_rows(bulk=True))
        channel_flux.report([self.path], reference(), out, start=0.5, end=1.5)
        for filename in ("index.html", "profiles.html"):
            html = (out / filename).read_text()
            cases = json.JSONDecoder().raw_decode(html, html.index('[{"name":'))[0]
            self.assertEqual(cases[0]["summary"]["start_s"], 0.5)
            self.assertEqual(cases[0]["summary"]["end_s"], 1.5)
            self.assertEqual(cases[0]["layers"][1]["total_pa"], 1.09375)
        with (out / "layers.csv").open() as src:
            self.assertEqual(len(list(csv.DictReader(src))), 5)


if __name__ == "__main__":
    unittest.main()
