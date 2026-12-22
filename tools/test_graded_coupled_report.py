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


def differences(run):
    for start, end in report.WINDOWS:
        for y in (0.38027744860413104, 0.5):
            for a, b in report.SEGMENTS:
                yield dict(
                    case=run.name,
                    mode=run.mode,
                    x_per_h=run.x,
                    height=run.height,
                    nz=run.nz,
                    clock_sha256=report.study.clock_digest(run.half),
                    start_s=start,
                    end_s=end,
                    x0=a,
                    x1=b,
                    y=y,
                    delta_pressure_pa=-0.002,
                    delta_advective_pa=end / 100000,
                    delta_normal_pa=0.000001 * y,
                    delta_top_advection_pa=-a * 0.0001,
                    delta_top_modeled_pa=0.0003,
                    delta_top_molecular_pa=-0.00000015,
                    delta_wall_pa=0.000025,
                    delta_storage_pa=0.0001,
                )


class Viewer(unittest.TestCase):
    def setUp(self):
        self.run = report.study.Scenario("limited", 4, 20)
        self.data = tables(self.run)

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
        self.assertNotIn("regions", window)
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

    def test_region_differences_join_by_case_window_and_actual_height(self):
        span = tables(report.study.Scenario("limited", 4, 20, nz=4, amplitude=2))
        tables_ = [a + b for a, b in zip(self.data, span, strict=True)]
        html = report.render(*tables_, regional=reversed(list(differences(self.run))))
        content = html.split('<script type="application/json" id="data">')[1].split(
            "</script>"
        )[0]
        plane, driven = json.loads(content)["cases"]
        for window in driven["windows"]:
            self.assertNotIn("regions", window)
        for window in plane["windows"]:
            low, middle = window["regions"]
            self.assertEqual(low["y"], 0.38027744860413104)
            self.assertEqual(middle["y"], 0.5)
            whole = middle["segments"][-1]
            self.assertEqual((whole["x0"], whole["x1"]), (1, 6))
            self.assertEqual(whole["pressure_pa"], -0.002)
            self.assertEqual(whole["advective_pa"], window["end"] / 100000)
            self.assertEqual(whole["normal_pa"], 0.0000005)
            self.assertEqual(middle["segments"][5]["top_advection_pa"], -0.0004)
            self.assertEqual(whole["top_modeled_pa"], 0.0003)
            self.assertEqual(whole["top_molecular_pa"], -0.00000015)
            self.assertEqual(whole["wall_pa"], 0.000025)
            self.assertEqual(whole["storage_pa"], 0.0001)

    def test_incomplete_or_ambiguous_regions_fail_before_output(self):
        rows_ = list(differences(self.run))
        for bad, message in (
            (rows_[:-1], "Incomplete regional comparison"),
            (rows_ + rows_[:1], "Duplicate region"),
            (rows_[len(report.SEGMENTS) :], "Inconsistent regional heights"),
        ):
            with (
                self.subTest(message=message),
                self.assertRaisesRegex(ValueError, message),
            ):
                report.render(*self.data, regional=bad)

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
