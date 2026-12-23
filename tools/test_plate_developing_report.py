"""Exercise the offline report with synthetic downstream comparisons."""

import csv
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import plate_developing as study
import plate_developing_report as viewer
from plate_stations import Station
from test_plate_developing import LINEAR, column


def _tables(case="base"):
    # The two spacing estimates interpolate the same columns at different x.
    key = dict(case=case, step=4, time=0.5)
    history = dict(
        key,
        nx=2,
        ny=4,
        height=0.4,
        length=2,
        re_l=100,
        dt_max=0.125,
        samples=1,
        mode="profile",
        k_scale=1,
        omega_scale=1,
        interval_steps=4,
        retries=0,
        courant=0.1,
        div_max=0,
        residual_fraction=-0.02,
        closure_fraction=1e-14,
        top_face_v_jump_rms=None,
        outlet_u_first=-0.2,
        outlet_backflow_m3_s=0.0008,
    )
    station = Station(LINEAR, 100, 125, 0.05, (0, 0.05), (0, 0.5))
    columns = [column(0.5), column(1.5)]
    sections = [
        dict(key, i=i, x=i + 0.5, **study.section(c, 0.1, 100), v_top=c[-1].v)
        for i, c in enumerate(columns)
    ]
    data = dict(history=[history], streamwise=sections, stations=[], profiles=[])
    for point, rows in study.compare(
        dict(key, station=1), station, columns, sections, 4.0, 0.1, 100
    ):
        data["stations"].append(point)
        data["profiles"].extend(rows)
    return data


class DevelopingReportTests(unittest.TestCase):
    def setUp(self):
        root = TemporaryDirectory()
        self.addCleanup(root.cleanup)
        self.source = Path(root.name)
        self.output = self.source / "new.html"

    def render(self, tables):
        for name, rows in tables.items():
            with (self.source / f"{name}.csv").open("w", newline="") as f:
                writer = csv.DictWriter(f, list(rows[0]))
                writer.writeheader()
                writer.writerows(rows)
        viewer.report(self.source, self.output)
        html = self.output.read_text(encoding="utf8")
        encoded = html.split('<script type="application/json" id="data">')[1]
        return json.loads(encoded.split("</script>")[0])

    def test_profiles_follow_their_spacing_estimate_and_keep_dns_separate(self):
        (sample,) = self.render(_tables())
        self.assertEqual(sample["residual_fraction"], -0.02)
        self.assertEqual([r["x"] for r in sample["stream"]], [0.5, 1.5])
        edge, momentum = sample["stations"]
        self.assertEqual((edge["method"], edge["x"]), ("edge", 1))
        self.assertEqual((momentum["method"], momentum["x"]), ("momentum", 1.25))
        self.assertEqual((edge["cf_dns"], edge["cf_ref"]), (0.02, 0.04))
        self.assertAlmostEqual(edge["growth_bias_pct"], 0)
        self.assertAlmostEqual(momentum["k_rms_pct"], 25)
        self.assertAlmostEqual(edge["profile"][1]["k"], 0.15)
        self.assertAlmostEqual(momentum["profile"][1]["k"], 0.1875)
        self.assertAlmostEqual(momentum["profile"][1]["k_ref"], 0.15)

    def test_missing_methods_and_ambiguous_matches_are_not_zero(self):
        tables = _tables()
        tables["stations"].pop()
        tables["profiles"] = tables["profiles"][:4]
        tables["stations"][0].update(
            match_count=2, match_x=None, match_cf=None, match_cf_bias_pct=None
        )
        (sample,) = self.render(tables)
        (station,) = sample["stations"]
        self.assertEqual(station["match_count"], 2)
        self.assertIsNone(station["match_cf_bias_pct"])

    def test_donor_control_preserves_signed_top_cell_velocity(self):
        tables = _tables("donor")
        tables["history"][0]["mode"] = "donor"
        tables["streamwise"][0]["v_top"] = -0.003
        tables["streamwise"][1]["v_top"] = 0.004
        (sample,) = self.render(tables)
        self.assertEqual(sample["mode"], "donor")
        self.assertEqual([s["v_top"] for s in sample["stream"]], [-0.003, 0.004])

    def test_limited_case_can_outlast_the_centered_run(self):
        tables = _tables()
        limited = _tables("limited")
        limited["history"][0].update(mode="limited", samples=2)
        for name, rows in limited.items():
            tables[name].extend(rows)
            tables[name].extend(dict(row, step=8, time=1.0) for row in rows)
        samples = self.render(tables)
        self.assertEqual(
            [(s["mode"], s["time"]) for s in samples],
            [("profile", 0.5), ("limited", 0.5), ("limited", 1.0)],
        )

    def test_invalid_tables_never_create_a_page(self):
        for table, change, error in [
            ("history", lambda rows: rows.append(rows[0]), "Duplicate.*history"),
            ("stations", lambda rows: rows.append(rows[0]), "Duplicate station"),
            (
                "stations",
                lambda rows: rows[0].update(match_count=1, match_x=None),
                "crossing",
            ),
            ("profiles", lambda rows: rows.pop(), "Incomplete stream or profile"),
            ("profiles", lambda rows: rows[0].update(station=2), "Unmatched profile"),
            ("profiles", lambda rows: rows[1].update(j=0), "Unexpected wall distance"),
            ("streamwise", lambda rows: rows[0].update(cf="nan"), "Nonfinite cf"),
            (
                "streamwise",
                lambda rows: rows[0].update(step=3),
                "does not match history",
            ),
        ]:
            with self.subTest(error=error):
                tables = _tables()
                change(tables[table])
                with self.assertRaisesRegex(ValueError, error):
                    self.render(tables)
                self.assertFalse(self.output.exists())

    def test_case_name_is_data_and_existing_output_is_protected(self):
        name = "</script><script>alert(1)</script>"
        (sample,) = self.render(_tables(name))
        self.assertEqual(sample["case"], name)
        original = self.output.read_text(encoding="utf8")
        self.assertNotIn(name, original)
        with self.assertRaises(FileExistsError):
            self.render(_tables())
        self.assertEqual(original, self.output.read_text(encoding="utf8"))


if __name__ == "__main__":
    unittest.main()
