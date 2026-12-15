"""Check station pooling, signed stresses and standalone HTML safety."""

from base64 import b64encode
from hashlib import sha256
import json
import math
import unittest

import graded_quadratic_report as report


def points(case="limited_x4_y20", start=80):
    return [
        dict(
            case=case,
            start_s=start,
            end_s=start + 40,
            x=x,
            y=y,
            measured_n=0.003,
            measured_s=0.004,
            linear_n=0.0,
            linear_s=0.004,
            qcr_n=0.003,
            qcr_s=0.002,
            holdout_linear_n=-0.003,
            holdout_linear_s=0.004,
            holdout_qcr_n=0.003,
            holdout_qcr_s=0.004,
            unused="excluded from the output",
        )
        for x in (1.5, 2, 2.5, 3, 4, 5, 5.5)
        for y in report.HEIGHTS
    ]


def embedded(html):
    return json.loads(
        html.split('<script type="application/json" id="data">')[1].split("</script>")[
            0
        ]
    )


class ReportTests(unittest.TestCase):
    def test_windows_and_heights_in_order_with_both_sources(self):
        rows = (
            points("donor_x8_y20_half", 0)
            + points()
            + points(start=40)
            + points(start=0)
        )
        html = report.render(rows[::-1])
        self.assertNotIn("excluded from the output", html)
        limited, donor = embedded(html)
        self.assertEqual(limited["case"], "limited_x4_y20")
        self.assertEqual(len(donor["windows"]), 1)
        self.assertEqual([w["end"] for w in limited["windows"]], [40, 80, 120])
        for w in limited["windows"]:
            self.assertEqual(
                [s["x"] for s in w["stations"]], [1.5, 2, 2.5, 3, 4, 5, 5.5]
            )
            for s in w["stations"]:
                self.assertEqual([p["y"] for p in s["points"]], list(report.HEIGHTS))
                self.assertEqual(len(s["points"]), 17)
                self.assertEqual(s["points"][0]["holdout_linear_n"], -0.003)
                self.assertAlmostEqual(s["errors"]["linear"], 0.6)
                self.assertAlmostEqual(s["errors"]["qcr"], 0.4)
                self.assertAlmostEqual(s["errors"]["holdout_linear"], 1.2)
                self.assertEqual(s["errors"]["holdout_qcr"], 0)

    def test_pool_before_normalization_and_zero_target(self):
        rows = points()
        for r in rows:
            if r["x"] == 4:
                r.update(measured_n=0, measured_s=0)
        window = embedded(report.render(rows))[0]["windows"][0]
        self.assertIsNone(window["stations"][4]["errors"]["linear"])
        expected = math.sqrt((6 * 3**2 + 4**2) / (6 * 5**2))
        self.assertAlmostEqual(window["errors"]["linear"], expected)

    def test_html_embeds_untrusted_case_names_only_as_json(self):
        name = "</script><script>alert('bad')</script>&\u2028"
        html = report.render(points(name))
        self.assertNotIn(name, html)
        self.assertEqual(embedded(html)[0]["case"], name)
        self.assertEqual(html.count("</script>"), 2)
        self.assertNotIn(".innerHTML", html)
        self.assertNotIn("<script src", html)
        self.assertIn("default-src 'none'", html)
        script = html.split("<script>")[1].split("</script>")[0]
        digest = b64encode(sha256(script.encode()).digest()).decode()
        self.assertIn("script-src 'sha256-" + digest + "'", html)

    def test_empty_duplicate_or_unmatched_rows_rejected(self):
        rows = points()
        for bad in (
            [],
            rows + rows[:1],
            rows[:-1],
            rows[17:],
            rows[1:] + [dict(rows[0], x=0)],
            rows[1:] + [dict(rows[0], y=0.1)],
        ):
            with self.assertRaises(ValueError):
                report.render(bad)

    def test_invalid_numeric_values_and_windows_rejected(self):
        rows = points()
        for k, value in (
            ("case", ""),
            ("start_s", 120),
            ("end_s", 1.2),
            ("start_s", True),
            ("qcr_s", None),
            ("holdout_linear_s", math.nan),
            ("measured_n", math.inf),
            ("linear_n", False),
        ):
            with self.subTest(key=k), self.assertRaises(ValueError):
                report.render([dict(rows[0], **{k: value})] + rows[1:])
        del rows[0]["holdout_qcr_s"]
        with self.assertRaisesRegex(ValueError, "holdout_qcr_s"):
            report.render(rows)


if __name__ == "__main__":
    unittest.main()
