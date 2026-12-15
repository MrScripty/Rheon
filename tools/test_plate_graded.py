"""Offline graded slab integrals and two downstream station controls."""

import csv
import io
import math
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from plate_compare import Cell, section
import plate_developing
import plate_feed
import plate_graded as graded
from plate_reference import Profile
from plate_stations import Station


def feed():
    # u_tau=1/4. U reaches one at y+=2, k and epsilon flatten at y+=1.
    p = Profile(4, 5, 0.125, 1.3, (0, 1, 2, 16), (0, 2, 4, 4))
    return plate_feed.Station(p, (0, 0.1, 0.2, 1.6), (0, 7, 7, 7), (4, 2, 2, 2))


class Feed(unittest.TestCase):
    def test_uniform_keeps_existing_values_and_csv(self):
        old = plate_feed.profile(feed(), 7, 3.75, 16)
        rows = plate_feed.layers(feed(), 7, 3.75, 16, 0)
        self.assertEqual([r[:4] + r[6:] for r in rows], old)
        self.assertEqual([r[4] for r in rows], [0, *(r[5] for r in rows[:-1])])
        self.assertEqual(rows[-1][5], 3.75)
        args = ["plate_graded.py", "feed", "dns", "7", "3.75", "16", "0"]
        with (
            patch("sys.argv", args),
            patch.object(plate_feed, "load", return_value=feed()),
            patch("sys.stdout", new_callable=io.StringIO) as out,
        ):
            graded.main()
        header, *data = csv.reader(out.getvalue().splitlines())
        self.assertEqual(header, "ny height re_l j lo hi u v_high k omega".split())
        self.assertEqual([tuple(map(float, r)) for r in data], rows)

    def test_geometric_slabs_preserve_flux_energy_and_mean_dissipation(self):
        # Doubling widths yield y+ faces 0, 1, 3, 7, 15.
        rows = plate_feed.layers(feed(), 4, 3.75, 16, 4 * math.log(2))
        flux = energy = dissipation = 0
        for j, (_, _, _, _, lo, hi, u, v, k, w) in enumerate(rows):
            self.assertAlmostEqual(lo, (2**j - 1) / 4)
            self.assertAlmostEqual(hi, (2 ** (j + 1) - 1) / 4)
            self.assertAlmostEqual(u, [0.25, 0.875, 1, 1][j])
            self.assertAlmostEqual(v, 0.1 * hi)
            self.assertAlmostEqual(k, 7 / 32 if j == 0 else 7 / 16)
            flux += (hi - lo) * u
            energy += (hi - lo) * k
            dissipation += (hi - lo) * 0.09 * k * w
        self.assertAlmostEqual(flux, 14 / 4)
        self.assertAlmostEqual(energy, 14.5 * 7 / 64)
        self.assertAlmostEqual(dissipation, 31 / 64)

    def test_invalid_growth_and_coverage(self):
        for growth in [-1, math.nan, math.inf, 1000]:
            with self.assertRaises(ValueError):
                plate_feed.layers(feed(), 4, 3.75, 16, growth)
        with self.assertRaisesRegex(ValueError, "outside the DNS"):
            plate_feed.layers(feed(), 4, 4.25, 16, 2)


def station(x, factor=1.0):
    # Re_L=100, u_tau=0.1 so y+=10y. Deliberate kink in V between
    # faces: the reference for a MAC cell uses its two face values.
    y = (0, 1, 1.25, 2, 5)
    p = Profile(8, 2.3, 0.02, 1.4, y, tuple(2 * factor * a for a in y))
    return Station(
        p,
        x * 100,
        (x + 0.25) * 100,
        0.05,
        (0, 0.01, 0.05, 0.02, 0.05),
        tuple(0.1 * a for a in y),
    )


_STATIONS = [station(0, 0.1), station(1), station(2)]
_HEADER = "nx ny length re_l time i j lo hi u v k omega p".split()


def records(faces):
    rows = []
    for i in range(4):
        for j, (lo, hi) in enumerate(zip(faces[:-1], faces[1:], strict=True)):
            y = (lo + hi) / 2
            a = [0.5, 1.5, 0.75, 1][i]
            # Perturb the third slab alone on top of streamwise variation.
            u = a * 2 * y + (0.1 if j == 2 else 0)
            v = a * 0.1 * y - (0.01 if j == 2 else 0)
            k = a * y + (0.1 if j == 2 else 0)
            rows.append([4, 4, 4, 100, 3, i, j, lo, hi, u, v, k, 5, 0])
    return rows


class Analysis(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.path = Path(temp.name) / "fields.csv"
        self.faces = [0, 0.05, 0.1, 0.2, 0.4]

    def write(self, rows):
        with self.path.open("w", newline="") as stream:
            writer = csv.writer(stream)
            writer.writerow(_HEADER)
            writer.writerows(rows)
        return self.path

    def test_weighted_norms_and_nonlinear_integrals_after_interpolation(self):
        rows = graded.compare(self.write(records(self.faces)), _STATIONS)
        self.assertEqual(
            [(s["station"], s["method"], s["x"]) for s in rows],
            [
                (1, "edge", 1),
                (1, "momentum", 1.25),
                (2, "edge", 2),
                (2, "momentum", 2.25),
            ],
        )
        s = rows[0]
        self.assertEqual(s["cells"], 3)
        self.assertAlmostEqual(s["y_plus"], 0.25)
        self.assertAlmostEqual(s["cf"], 0.04)
        self.assertAlmostEqual(s["cf_sampling_pct"], 100)
        self.assertAlmostEqual(s["cf_field_pct"], 0)
        self.assertAlmostEqual(rows[1]["cf_bias_pct"], 150)
        # Reference U for three centres inside delta99. Third cell has
        # twice the weight of each of its neighbours nearer the wall.
        norm = math.sqrt(0.05**2 + 0.15**2 + 2 * 0.3**2)
        expected = 100 * math.sqrt(2) * 0.1 / norm
        self.assertAlmostEqual(s["u_rms_pct"], expected)
        self.assertAlmostEqual(s["k_rms_pct"], 2 * expected)
        self.assertAlmostEqual(s["v_rms_pct"], 2 * expected)

        def theta(a, b, c, d):
            return (
                5 * a * (1 - a) + 5 * b * (1 - b) + 10 * c * (1 - c) + 20 * d * (1 - d)
            )

        actual = theta(0.05, 0.15, 0.4, 0.6)
        target = theta(0.05, 0.15, 0.3, 0.6)
        inlet = theta(0.005, 0.015, 0.03, 0.06)
        self.assertAlmostEqual(s["re_theta"], actual)
        self.assertAlmostEqual(s["re_theta_ref"], target)
        self.assertAlmostEqual(s["re_theta_in"], inlet)
        self.assertAlmostEqual(
            s["growth_bias_pct"], 100 * (actual - target) / (target - inlet)
        )

    def test_uniform_matches_existing_station_comparison(self):
        path = self.write(records([0, 0.1, 0.2, 0.3, 0.4]))
        _, _, columns = graded.snapshot(path)
        profiles = [
            dict(x=i + 0.5, **section(c, 0.1, 100)) for i, c in enumerate(columns)
        ]
        inlet = [Cell(u, 0, 0, 5, 0) for u in (0.01, 0.03, 0.05, 0.07)]
        re_in = section(inlet, 0.1, 100)["re_theta"]
        scores = graded.compare(path, _STATIONS)
        for n, sample in enumerate(_STATIONS[1:]):
            expected = plate_developing.compare(
                {}, sample, columns, profiles, re_in, 0.1, 100
            )
            for score, (control, _) in zip(
                scores[n * 2 : n * 2 + 2], expected, strict=True
            ):
                for k in control.keys() & score.keys():
                    if isinstance(control[k], float):
                        self.assertAlmostEqual(score[k], control[k], msg=k)
                    else:
                        self.assertEqual(score[k], control[k], msg=k)

    def test_incomplete_or_malformed_grid(self):
        rows = records(self.faces)
        for data in [[], rows[:-1], rows + rows, rows[::-1]]:
            with self.assertRaises(ValueError):
                graded.compare(self.write(data), _STATIONS)
        for field, value in [
            ("length", 1),
            ("time", -1),
            ("ny", 5),
            ("j", 3),
            ("lo", 0.01),
            ("hi", 0.051),
            ("k", -1),
            ("omega", 0),
            ("p", math.nan),
        ]:
            bad = [r[:] for r in rows]
            bad[4][_HEADER.index(field)] = value
            with self.subTest(field=field), self.assertRaises(ValueError):
                graded.compare(self.write(bad), _STATIONS)

    def test_compare_cli_validates_every_case_before_writing(self):
        first = self.write(records(self.faces))
        second = first.with_name("second.csv")
        args = ["plate_graded.py", "compare", "dns", str(first), str(second)]
        with (
            patch("sys.argv", args),
            patch.object(graded.plate_stations, "load", return_value=_STATIONS),
            patch("sys.stdout", new_callable=io.StringIO) as out,
            patch("sys.stderr", new_callable=io.StringIO) as err,
        ):
            second.write_text(first.read_text().splitlines()[0] + "\n")
            with self.assertRaises(SystemExit) as failure:
                graded.main()
            self.assertEqual(failure.exception.code, 2)
            self.assertIn("incomplete final field", err.getvalue())
            self.assertEqual(out.getvalue(), "")
            second.write_text(first.read_text())
            graded.main()
        cases = [r["case"] for r in csv.DictReader(out.getvalue().splitlines())]
        self.assertEqual(cases, [str(first)] * 4 + [str(second)] * 4)

    def test_missing_stations_and_out_of_range_coordinates(self):
        path = self.write(records(self.faces))
        for stations in [
            _STATIONS[:2],
            [*_STATIONS[:2], station(3.4)],
            [_STATIONS[0], station(0.4), _STATIONS[2]],
        ]:
            with self.assertRaises(ValueError):
                graded.compare(path, stations)
        for height in [0.21, 0.6]:
            with self.assertRaisesRegex(ValueError, "height"):
                graded.compare(
                    self.write(records([0, 0.05, 0.1, 0.2, height])), _STATIONS
                )


if __name__ == "__main__":
    unittest.main()
