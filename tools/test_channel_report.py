"""The offline report and its CSV exports must use the same samples."""

import csv
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import channel_report
from test_channel_compare import history, reference


class ReportTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)

    def fixture(self, name, **kwargs):
        path = self.root / (name + ".csv")
        rows = history(**kwargs)
        with path.open("w", newline="", encoding="utf-8") as out:
            writer = csv.DictWriter(out, fieldnames=list(rows[0]))
            writer.writeheader()
            writer.writerows(rows)
        return path

    def test_profiles_and_history_use_their_respective_complete_blocks(self):
        paths = [self.fixture("base"), self.fixture("closure", wale=True, bulk=True)]
        channel_report.write_report(self.root, reference(), paths)
        page = (self.root / "index.html").read_text(encoding="utf-8")
        self.assertNotIn("{{DATA}}", page)
        data = json.JSONDecoder().raw_decode(page, page.index('[{"name":'))[0]
        self.assertEqual([c["name"] for c in data], ["base", "closure"])
        with (self.root / "summary.csv").open(encoding="utf-8") as src:
            summary = list(csv.DictReader(src))
        with (self.root / "profiles.csv").open(encoding="utf-8") as src:
            profiles = list(csv.DictReader(src))
        self.assertEqual(len(profiles), 8)
        for i, case in enumerate(data):
            self.assertEqual(case["summary"]["start_s"], 1)
            self.assertEqual(len(case["history"]), 3)
            self.assertEqual(case["history"][0]["end_s"], 0.5)
            self.assertEqual(case["summary"]["bulk"], float(summary[i]["bulk"]))
            self.assertEqual(case["profiles"][0]["u"], float(profiles[4 * i]["u"]))
        self.assertEqual(summary[0]["cw"], "")
        self.assertEqual(float(summary[1]["cw"]), 0.375)

    def test_duplicate_cases_and_interrupted_exports_do_not_create_a_report(self):
        path = self.fixture("base")
        out = self.root / "out"
        with self.assertRaisesRegex(ValueError, "duplicate"):
            channel_report.write_report(out, reference(), [path, path])
        second = self.fixture("other")
        second.write_text("", encoding="utf-8")
        with self.assertRaises(ValueError):
            channel_report.write_report(out, reference(), [path, second])
        self.assertFalse(out.exists())


if __name__ == "__main__":
    unittest.main()
