"""Validate the offline report against the growth study's own table join."""

from base64 import b64encode
from hashlib import sha256
import json
import math
import unittest
from unittest.mock import patch

import graded_growth_report as report
import graded_growth_study as study
from test_graded_growth_study import rows


def example():
    case = study.Scenario("limited", 4, 20)
    summaries = rows(case)
    points = []
    for r in summaries:
        x = r["x"]
        r.update(
            start_s=r["end_s"] - 40,
            measured_width_h=0.45 if x else None,
            width_h=0.39 if x else None,
            measured_peak_shear_pa=0.012,
            peak_shear_pa=0.006,
            combined_peak_shear_pa=0.009,
        )
        for y in study.growth.HEIGHTS if x else study.growth.UPPER:
            points.append(
                dict(
                    case=case.name,
                    x=x,
                    y=y,
                    start_s=r["start_s"],
                    end_s=r["end_s"],
                    u=0.45 * y,
                    measured_u=0.5 * y,
                    modeled_pa=0.006,
                    measured_shear_pa=0.012,
                    combined_shear_pa=0.009,
                    plane_time_uv=-0.004,
                    stationary_uv=0.001,
                    plane_time_u2=0.015,
                    plane_time_v2=0.009,
                )
            )
    cfl = {
        x: [(y, 0.48 * y, None, 0.011) for y in study.growth.HEIGHTS] for x in (1, 4, 6)
    }
    with (
        patch.object(study, "scenarios", return_value=[case]),
        patch.object(study.growth, "cfl3d", return_value=cfl),
        patch.object(study.anisotropy, "rows", return_value=[]),
    ):
        return study.tables(None, None, [(summaries, points)])


def data(html):
    return json.loads(
        html.split('<script type="application/json" id="data">')[1].split("</script>")[
            0
        ]
    )


class ReportTests(unittest.TestCase):
    def setUp(self):
        self.rows, self.pts = example()

    def test_ordered_case_windows_and_true_cfl_coverage(self):
        html = report.render(reversed(self.rows), reversed(self.pts))
        (case,) = data(html)
        self.assertEqual(case["case"], "limited_x4_y20")
        self.assertEqual([w["end"] for w in case["windows"]], [40, 80, 120])
        for window in case["windows"]:
            stations = window["stations"]
            self.assertEqual(tuple(r["x"] for r in stations), study.growth.STATIONS)
            self.assertIsNone(stations[0]["width_h"])
            self.assertEqual(len(stations[0]["points"]), 8)
            self.assertEqual(stations[0]["points"][0]["y"], 1.1)
            for row in stations:
                covered = row["x"] in (1, 4, 6)
                self.assertEqual(row["cfl3d_width_h"] is not None, covered)
                self.assertAlmostEqual(row["temporal_shear_rms_pa"], 0.004)
                self.assertAlmostEqual(row["stationary_shear_rms_pa"], 0.001)
                for p in row["points"]:
                    self.assertEqual(p["cfl3d_u"] is not None, covered)
                    self.assertEqual(p["cfl3d_shear_pa"] is not None, covered)
                    self.assertEqual(p["stationary_shear_pa"], -0.001)
                    self.assertEqual(p["temporal_shear_pa"], 0.004)
                    self.assertAlmostEqual(
                        p["combined_shear_pa"], p["modeled_pa"] + 0.003
                    )

    def test_vortex_and_legacy_cases(self):
        for row in self.rows:
            del row["vortex_amplitude_m_s"], row["vortex_frequency_hz"]
        for hz, suffix in ((0, "fixed"), (0.25, "travel")):
            name = "limited_z4_" + suffix
            self.rows.extend(
                [
                    dict(
                        r,
                        case=name,
                        nz=4,
                        vortex_amplitude_m_s=0.05,
                        vortex_frequency_hz=hz,
                    )
                    for r in self.rows[:30]
                ]
            )
            self.pts.extend([dict(r, case=name) for r in self.pts[:537]])
        cases = data(report.render(self.rows, self.pts))
        self.assertEqual(
            [(c["vortex_amplitude_m_s"], c["vortex_frequency_hz"]) for c in cases],
            [(0, 0), (0.05, 0), (0.05, 0.25)],
        )

    def test_case_name_never_becomes_markup(self):
        name = "</script><script>alert('unsafe')</script>&\u2028"
        for r in self.rows + self.pts:
            r["case"] = name
        html = report.render(self.rows, self.pts)
        self.assertNotIn(name, html)
        self.assertEqual(data(html)[0]["case"], name)
        self.assertEqual(html.count("</script>"), 2)
        self.assertNotIn(".innerHTML", html)
        self.assertNotIn("<script src", html)
        script = html.split("<script>")[1].split("</script>")[0]
        digest = b64encode(sha256(script.encode()).digest()).decode()
        self.assertIn("script-src 'sha256-" + digest + "'", html)
        self.assertIn("default-src 'none'", html)

    def test_invalid_joins_are_rejected_before_emitting_a_chart(self):
        for summaries, points in (
            ([], []),
            (self.rows + self.rows[:1], self.pts),
            (self.rows, self.pts + self.pts[:1]),
            (self.rows[:-1], self.pts),
            (self.rows, self.pts[:-1]),
            (self.rows[:-1], self.pts[:-19]),
            (self.rows[:-1] + [dict(self.rows[-1], nz=8)], self.pts),
        ):
            with self.assertRaises(ValueError):
                report.render(summaries, points)

    def test_bad_values_cannot_silently_become_missing_values(self):
        for field, value in (
            ("u", None),
            ("measured_u", math.nan),
            ("modeled_pa", True),
            ("cfl3d_u", math.inf),
        ):
            with self.subTest(field=field), self.assertRaisesRegex(ValueError, field):
                report.render(
                    self.rows, self.pts[:-1] + [dict(self.pts[-1], **{field: value})]
                )


if __name__ == "__main__":
    unittest.main()
