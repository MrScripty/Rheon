"""Pairing, independent coverage and standalone report projection."""

from base64 import b64encode
from hashlib import sha256
import json
import math
import unittest

import graded_coupled_report as report
from test_graded_growth_study import rows


def tables(run):
    summaries, stations, points = [], [], []
    for slot, law in enumerate(("linear", "qcr2000")):
        for row in rows(run):
            x = row.pop("x")
            row.update(law=law, start_s=row["end_s"] - 40)
            if x == 0:
                summaries.append(
                    dict(
                        row,
                        reattachment=6.7 if slot else None,
                        growth_u_rmse=0.1,
                        growth_v_rmse=0.03,
                        growth_shear_rmse_pa=0.002,
                        bottom_cp_rms=0.01,
                        top_cp_rms=0.02,
                    )
                )
            stations.append(
                dict(row, x=x, u_rmse=0.1, v_rmse=0.01, shear_rmse_pa=0.0002)
            )
            for y in report.growth.UPPER if x == 0 else report.growth.HEIGHTS:
                points.append(
                    dict(
                        row,
                        x=x,
                        y=y,
                        measured_u=2 * y,
                        measured_v=-x,
                        measured_shear_pa=0.01,
                        u=y + slot,
                        v=slot - x,
                        modeled_pa=0.005 + slot / 1000,
                        extra="</script><script>bad()</script>",
                    )
                )
    return summaries, stations, points


class Viewer(unittest.TestCase):
    def setUp(self):
        self.data = tables(report.study.Scenario("limited", 4, 20))

    def test_unordered_complete_cases_keep_signed_data_and_nulls(self):
        other = tables(report.study.Scenario("donor", 8, 20, True))
        all_rows = [(a + b)[::-1] for a, b in zip(self.data, other, strict=True)]
        html = report.render(*all_rows)
        content = html.split('<script type="application/json" id="data">')[1].split(
            "</script>"
        )[0]
        parsed = json.loads(content)
        self.assertEqual(parsed["measured"], 6.26)
        self.assertEqual(parsed["uncertainty"], 0.1)
        donor, limited = parsed["cases"]
        self.assertEqual(donor["case"], "donor_x8_y20_half")
        self.assertIn("Half step", donor["label"])
        self.assertEqual(limited["case"], "limited_x4_y20")
        self.assertEqual([w["end"] for w in limited["windows"]], [40, 80, 120])
        window = limited["windows"][-1]
        self.assertIsNone(window["summary"]["linear"]["reattachment"])
        self.assertEqual(window["summary"]["qcr2000"]["reattachment"], 6.7)
        stations = window["stations"]
        self.assertEqual([s["x"] for s in stations], list(report.growth.STATIONS))
        self.assertEqual(
            [p["y"] for p in stations[0]["points"]], list(report.growth.UPPER)
        )
        knot = stations[-1]["points"][0]
        self.assertEqual(knot["measured"]["v"], -6)
        self.assertEqual(knot["linear"]["modeled_pa"], 0.005)
        self.assertEqual(knot["qcr2000"]["modeled_pa"], 0.006)

    def test_self_contained_html_and_verifiable_script(self):
        html = report.render(*self.data)
        self.assertNotIn("bad()", html)
        self.assertNotIn(".innerHTML", html)
        self.assertNotIn("<script src", html)
        self.assertEqual(html.count("</script>"), 2)
        self.assertIn("default-src 'none'", html)
        script = html.split("<script>")[1].split("</script>")[0]
        digest = b64encode(sha256(script.encode()).digest()).decode()
        self.assertIn("script-src 'sha256-" + digest + "'", html)

    def test_duplicate_and_one_sided_comparisons_fail(self):
        for index, rows_ in enumerate(self.data):
            with self.subTest(index=index):
                bad = list(self.data)
                bad[index] = rows_ + rows_[-1:]
                with self.assertRaisesRegex(ValueError, "Duplicate qcr2000"):
                    report.render(*bad)
                bad[index] = rows_[:-1]
                with self.assertRaisesRegex(ValueError, "Incomplete stress comparison"):
                    report.render(*bad)

    def test_mismatched_inputs_and_bad_values_fail_before_output(self):
        for index, field, value, message in [
            (0, "clock_sha256", "changed", "Unexpected settings or clock"),
            (1, "case", "</script><script>bad()</script>", "Unexpected case"),
            (1, "shear_rmse_pa", math.inf, "finite growth field shear_rmse_pa"),
            (2, "measured_u", 1, "Conflicting measurements"),
            (2, "modeled_pa", False, "finite growth field modeled_pa"),
            (2, "law", "unknown", "Unexpected case or stress law"),
        ]:
            bad = list(self.data)
            bad[index] = [dict(bad[index][0], **{field: value}), *bad[index][1:]]
            with self.subTest(field=field), self.assertRaisesRegex(ValueError, message):
                report.render(*bad)


if __name__ == "__main__":
    unittest.main()
