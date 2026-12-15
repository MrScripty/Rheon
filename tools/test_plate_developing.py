"""Synthetic comparisons independent of the KTH tables and solver."""

import csv
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from plate_compare import Cell, section
import plate_developing as study
import plate_feed
from plate_reference import Profile
from plate_stations import Station


# Unit wall spacing. U = 0.2 y+, V = 0.01 y+, k = 0.1 y+.
LINEAR = Profile(8.0, 3.2, 0.02, 1.4, (0.0, 5.0), (0.0, 10.0))


def column(factor):
    return [
        Cell(factor * 0.2 * y, factor * 0.01 * y, factor * 0.1 * y, 5.0, 0.0)
        for y in (0.5, 1.5, 2.5, 3.5)
    ]


class Comparisons(unittest.TestCase):
    def test_against_means_and_face_averages(self):
        station = Station(LINEAR, 100, 125, 0.05, (0, 0.05), (0, 0.5))
        columns = [column(0.5), column(1.5)]
        sections = [
            dict(x=i + 0.5, **section(col, 0.1, 100)) for i, col in enumerate(columns)
        ]
        (s, rows), (alt, _) = study.compare(
            {}, station, columns, sections, 4.0, 0.1, 100
        )
        self.assertEqual((s["method"], s["x"], s["cells"]), ("edge", 1.0, 3))
        self.assertAlmostEqual(s["re_theta_ref"], 7.6)
        self.assertAlmostEqual(s["re_theta"], 7.6)
        self.assertAlmostEqual(s["cf"], 0.04)
        for name in ("u", "v", "k"):
            self.assertAlmostEqual(s[name + "_rms_pct"], 0.0)
        self.assertAlmostEqual(rows[0]["u_ref"], 0.1)
        self.assertAlmostEqual(rows[-1]["v_ref"], 0.035)
        self.assertAlmostEqual(rows[1]["k_ref"], 0.15)
        self.assertAlmostEqual(s["growth_bias_pct"], 0.0)
        self.assertAlmostEqual(s["cf_sampling_pct"], 100.0)
        self.assertAlmostEqual(s["cf_field_pct"], 0.0)
        self.assertEqual((alt["method"], alt["x"]), ("momentum", 1.25))
        self.assertAlmostEqual(alt["u_rms_pct"], 25.0)
        self.assertAlmostEqual(alt["cf_bias_pct"], 150.0)
        self.assertAlmostEqual(alt["cf_field_pct"], 50.0)
        self.assertEqual(
            list(study.compare({}, station, columns, sections, 4.0, 0.1, 50)), []
        )

    def test_thickness_crossings_require_unique_location(self):
        def result(*values):
            return study.thickness_match(
                [dict(x=i, re_theta=x, cf=0.03 * i) for i, x in enumerate(values)],
                1,
                0.02,
            )

        match = result(0, 3)
        self.assertAlmostEqual(match["match_x"], 1 / 3)
        self.assertAlmostEqual(match["match_cf_bias_pct"], -50)
        self.assertEqual(result(0, 1, 2)["match_count"], 1)
        for args, count in [((0, 2, 0), 2), ((1, 1), 2), ((5, 7), 0)]:
            r = result(*args)
            self.assertEqual(r["match_count"], count)
            self.assertIsNone(r["match_x"])
            self.assertIsNone(r["match_cf_bias_pct"])

    def test_verify_inlet_modes_against_one_station(self):
        source = plate_feed.Station(LINEAR, (0, 0.5), (0, 50), (2, 2))
        config = dict(ny=4, height=0.4, re_l=100, k_scale=2, omega_scale=0.5)
        for mode in ("profile", "normal", "flat", "flush"):
            config["mode"] = mode
            if mode == "flat":
                config.update(k_scale=1, omega_scale=1)
            layers = []
            for j, c in enumerate(column(1.0)):
                w = 0.02 / (0.09 * c.k)
                layers.append(
                    dict(
                        u=c.u,
                        v_high=0 if mode == "normal" else 0.01 * (j + 1),
                        k_initial=0.00015 if mode == "flush" else c.k,
                        omega_initial=100 if mode == "flush" else w,
                        k_in=0.00015 if mode == "flat" else c.k * config["k_scale"],
                        omega_in=100 if mode == "flat" else w * config["omega_scale"],
                    )
                )
            study.check_inlet(source, config, layers)
            layers[1]["omega_in"] *= 1.0001
            with self.assertRaisesRegex(ValueError, "omega_in"):
                study.check_inlet(source, config, layers)

    def test_top_face_variation_uses_only_the_common_interval(self):
        faces = [
            dict(x_mid=x, v_top=v)
            for x, v in [
                (None, None),
                (0.1, 10),
                (0.25, 1),
                (0.5, 4),
                (0.75, 0),
                (0.9, 8),
            ]
        ]
        self.assertAlmostEqual(study.top_velocity_variation(faces), (25 / 2) ** 0.5)
        self.assertIsNone(study.top_velocity_variation(faces[:3]))

    def test_snapshot_membership_and_inventory(self):
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / "fields.csv"
            history = [dict(step=3, time=0.5, nx=2, ny=4, k_after=0.2, omega_after=5)]
            records = [
                [3, 0.5, i, j, *c] for i in range(2) for j, c in enumerate(column(1.0))
            ]

            def load(rows):
                with path.open("w", newline="") as f:
                    out = csv.writer(f)
                    out.writerow("step time i j u v k omega p".split())
                    out.writerows(rows)
                return list(study.snapshots(path, history))

            self.assertEqual(load(records)[0][1][1], column(1.0))
            for rows in (records[:-1], records * 2, records[::-1]):
                with self.assertRaises(ValueError):
                    load(rows)
            for i, value in [
                (0, 4),
                (1, 1),
                (5, "nan"),
                (6, -1),
                (6, 0.01),
                (7, 0),
                (7, 1),
            ]:
                first = list(records[0])
                first[i] = value
                with self.assertRaises(ValueError):
                    load([first, *records[1:]])


if __name__ == "__main__":
    unittest.main()
