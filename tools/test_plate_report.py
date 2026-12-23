"""Projection of the actual plate comparison tables into the offline report."""

import csv
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import plate_compare
import plate_report
from test_plate_compare import _dns, _rows


class PlateReportTests(unittest.TestCase):
    def setUp(self):
        work = TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.dest = Path(work.name) / "view"
        self.inputs = []
        for name, turbulent in (("flow", True), ("zero24", False)):
            path = Path(work.name) / f"{name}.csv"
            rows = _rows(turbulent=turbulent)
            with path.open("w", newline="", encoding="utf8") as f:
                w = csv.DictWriter(f, list(rows[0]))
                w.writeheader()
                w.writerows(rows)
            self.inputs.append(path)

    def render(self):
        plate_report.report(self.dest)
        text = (self.dest / "index.html").read_text(encoding="utf8")
        payload = text.split('<script type="application/json" id="data">')[1].split(
            "</script>"
        )[0]
        return json.loads(payload)

    def edit(self, name, mutate):
        path = self.dest / f"{name}.csv"
        with path.open(newline="", encoding="utf8") as f:
            rows = list(csv.DictReader(f))
        mutate(rows)
        with path.open("w", newline="", encoding="utf8") as f:
            writer = csv.DictWriter(f, list(rows[0]))
            writer.writeheader()
            writer.writerows(rows)

    def test_render_preserves_every_crossing_profile_and_excludes_controls(self):
        plate_compare.report(self.inputs, _dns(), self.dest)
        first, last = self.render()
        self.assertEqual((first["time"], last["time"]), (0.5, 1))
        self.assertEqual(last["case"], "flow")
        self.assertEqual(last["eddy_work"], 0.25)
        self.assertEqual(last["produced"], 0.125)
        self.assertEqual([m["x"] for m in last["stations"]], [0.25, 0.5, 0.75])
        for i, station in enumerate(last["stations"], 1):
            self.assertEqual(station["crossing"], i)
            self.assertEqual(station["profile"], [[8.0, 0.375, 0.5], [24.0, 0.75, 1.0]])

    def test_unreached_stations_and_missing_layers_are_distinct(self):
        plate_compare.report(self.inputs, _dns(target=200), self.dest)
        self.assertEqual(self.render()[0]["stations"], [])
        plate_compare.report(self.inputs, _dns(tau=10), self.dest)
        point = self.render()[0]["stations"][0]
        self.assertIsNone(point["u_relative_pct"])
        self.assertEqual(point["profile"], [])

    def test_inconsistent_rows_are_rejected_before_replacing_report(self):
        plate_compare.report(self.inputs, _dns(), self.dest)
        self.render()
        previous = (self.dest / "index.html").read_bytes()
        mutations = [
            ("stations", lambda rows: rows.append(rows[0]), "Duplicate station"),
            ("stations", lambda rows: rows[0].update(ny=6), "Mismatched plate"),
            ("profiles", lambda rows: rows.pop(), "Incomplete station"),
            (
                "profiles",
                lambda rows: rows[0].update(x=0.375),
                "Profile does not match",
            ),
            ("streamwise", lambda rows: rows[0].update(cf="NaN"), "Nonfinite"),
        ]
        for name, mutate, error in mutations:
            with self.subTest(error=error):
                plate_compare.report(self.inputs, _dns(), self.dest)
                self.edit(name, mutate)
                with self.assertRaisesRegex(ValueError, error):
                    self.render()
                self.assertEqual((self.dest / "index.html").read_bytes(), previous)

    def test_case_name_is_text_inside_embedded_json(self):
        plate_compare.report(self.inputs, _dns(), self.dest)
        name = "</script><script>alert(1)</script>"

        def replace(rows):
            for row in rows:
                if row["case"] == "flow":
                    row["case"] = name

        for table in ("history", "streamwise", "stations", "profiles"):
            self.edit(table, replace)
        self.assertEqual(self.render()[0]["case"], name)
        self.assertNotIn(name, (self.dest / "index.html").read_text(encoding="utf8"))


if __name__ == "__main__":
    unittest.main()
