"""Independent source attribution on eight analytically clipped bracket faces."""

import csv
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import bracket_footprint
from bracket_response import ENERGY, STRIP_WORK
from bracket_wall_sources import HEADER, analyse, configuration, sources
from test_bracket_pressure_tiles import fixture


def read(path):
    with path.open(newline="") as stream:
        return list(csv.DictReader(stream))


def write(path, fields, rows):
    with path.open("w", newline="") as stream:
        writer = csv.writer(stream)
        writer.writerow(fields)
        writer.writerows(rows)


def run(folder, core):
    # The 32³ fixture has three complete refined squares. Two belong
    # to the upstream face and one to the lower cap. All others use
    # explicit fallback, signed here by the outward normal.
    fixture(folder, 32)
    units = read(folder/"units.csv")
    balance = read(folder/"balance.csv")
    output, work = [], []
    for r, amplitude in zip(balance, (100., -2., 6.), strict=True):
        step = r["step"], r["time_s"], r["dt_s"], r["edge"]
        work.append([*step, *([0.]*(len(ENERGY)-5)), 8, 0., 0.])
        if core != "full":
            r["wall_method"] += "#core="+core
        a = amplitude/1024
        # Complete opposing planes have equal areas. The signed fallback
        # integral equals the area omitted on each negative face.
        r.update(fallback_x_n=2*a, fallback_z_n=a, strip_wall_x_n=4*a, strip_wall_z_n=-3*a,
                 strip_x_n=6*a, strip_z_n=8*a)
        for i, patch in enumerate(units):
            x, y, z = (float(patch["n"+d]) for d in "xyz")
            terms = (amplitude*(x+y+z)*float(patch["area_m2"]), 0., 0., 0.)
            if patch["wall_stencil"] == "strip":
                terms = (0., 2*a, 5*a, -2*a) if x else (0., -3*a, 7*a, a)
            transverse = (-4 if x else 0 if y else 1)*a
            output.append([*step, core, 6, 0, 0, i, patch["cell"], *terms, transverse])
    write(folder/"sources.csv", HEADER, output)
    write(folder/"viscous.csv", (*ENERGY, *STRIP_WORK), work)
    write(folder/"balance.csv", balance[0], [r.values() for r in balance])


class SourceTests(unittest.TestCase):
    def setUp(self):
        root = TemporaryDirectory()
        self.addCleanup(root.cleanup)
        self.folder = Path(root.name)

    def test_signed_hold_means_omit_ramp_and_count_direct_wall_once(self):
        for core in ("full", "all"):
            directory = self.folder/core
            run(directory, core)
            data = analyse(directory)
            json.dumps(data, allow_nan=False)
            self.assertEqual((data["columns"], data["core"], data["hold_steps"]), (6, core, 2))
            self.assertEqual(len(data["faces"]), 9)
            # Unequal accepted durations give (-2 + 3*6)/4 = 4.
            a = 4/1024
            total = data["faces"]["Total"]
            for key, factor in [("fallback", 3), ("wall", 1), ("primary", 17),
                                ("transverse", -3), ("strip", 14), ("total", 17)]:
                self.assertAlmostEqual(total[key+"_n"], factor*a)
            self.assertAlmostEqual(total["pressure_n"], 4*(.2552-2*.0924))
            self.assertAlmostEqual(total["shear_n"], 4*(2*.1995-.1628))
            face = data["faces"]["−X 0.21"]
            self.assertAlmostEqual(face["fallback_n"], -4*.2552+2*a)
            self.assertAlmostEqual(face["strip_n"], 6*a)
            self.assertAlmostEqual(data["faces"]["+Y 0.42"]["fallback_n"], 4*.1628)
            tiles = {(t["face"], t["tile_u"], t["tile_v"]): t for t in data["tiles"]}
            self.assertEqual(len(tiles), len(data["tiles"]))
            cap = tiles["−Z 0.28", 9, 9]
            self.assertAlmostEqual(cap["wall_n"], -3*a)
            self.assertAlmostEqual(cap["total_n"], 8*a)
            self.assertAlmostEqual(tiles["−X 0.21", 10, 12]["primary_n"], 5*a)

    def test_graded_tip_keeps_all_links_and_source_labels_must_match(self):
        def make(name, outer):
            folder = fixture(self.folder/name, 96, tip=True, outer=outer, minimum=6 if outer else None)
            units = read(folder/"units.csv")
            balance = read(folder/"balance.csv")
            clocks = [(r["step"], r["time_s"], r["dt_s"], 96) for r in balance]
            core = f"tip#outer={outer}#first=6" if outer else "full"
            write(folder/"sources.csv", HEADER,
                  ([*clock, core, 17, 0, 0, i, p["cell"], 0., 0., 0., 0., 0.]
                   for clock in clocks for i, p in enumerate(units)))
            write(folder/"viscous.csv", (*ENERGY, *STRIP_WORK),
                  ([*clock, *([0.]*(len(ENERGY)-5)), 32, 0., 0.] for clock in clocks))
            return folder

        before = bracket_footprint.read(make("full", None))
        folder = make("graded", 8)
        after = bracket_footprint.read(folder)
        result = bracket_footprint.compare(before, after)
        self.assertEqual(after[0]["core"], "tip")
        self.assertEqual(result["outer_strips"], 8)
        self.assertEqual(result["first_layers"], 6)
        self.assertEqual(result["reduced_columns"], 5)
        self.assertEqual(result["selected_columns"], result["control_columns"])
        for name in ("Total", "+X 0.79"):
            self.assertEqual(result["face_changes"][name]["excluded"], 0)
            self.assertEqual(result["face_changes"][name]["reduced_columns"], 5)
        path = folder/"sources.csv"
        path.write_text(path.read_text().replace("#first=6", "#first=3", 1))
        with self.assertRaisesRegex(ValueError, "core or counts"):
            analyse(folder)
        with self.assertRaisesRegex(ValueError, "exclusion"):
            configuration([""]*6 + ["1", "0"], 96, "tip#outer=8", 17)

    def test_tampered_sources_at_a_partial_footprint_and_both_normal_signs(self):
        # A small isolated interval exercises the streaming checks without
        # rebuilding unrelated geometry for each malformed field.
        sites = [("0", "18", "x", 2., "a"), ("1", "25", "x", .5, "b"),
                 ("2", "29", "y", 0., "c"), ("3", "41", "z", 0., "d")]
        ref = dict(time_s=.5, dt_s=.5,
                   strip_x_n=14., strip_wall_x_n=3., fallback_x_n=4.,
                   strip_y_n=0., strip_wall_y_n=0., fallback_y_n=-6.,
                   strip_z_n=0., strip_wall_z_n=0., fallback_z_n=2.)
        values = [(0., 1., 10., -3., -1.), (4., 2., 5., 2., -1.),
                  (-6., 0., 0., 0., 0.), (2., 0., 0., 0., 0.)]
        original = [[1, .5, .5, 32, "x", 6, 2, 3, index, cell, *terms]
                    for (index, cell, *_), terms in zip(sites, values, strict=True)]

        def check(rows, header=HEADER):
            write(self.folder/"sources.csv", header, rows)
            impulses = {key: ([0.]*4, [0.]*4) for *_, key in sites}
            return sources(self.folder, 32, "x", 6, sites, [ref], 0, impulses)

        self.assertEqual(check(original), (2, 3))
        for index, key, value, message in [
            (0, "step", 2, "clock"), (1, "dt_s", .25, "clock"),
            (2, "time_s", .75, "clock"), (1, "edge", 64, "grid"),
            (0, "core", "all", "core"), (0, "columns", 5, "counts"),
            (0, "excluded", -1, "exclusion"), (1, "conflicts", 0, "counts"),
            (3, "patch", 0, "patch or cell"), (1, "cell", 9, "patch or cell"),
            (1, "primary_n", "nan", "Nonfinite"), (3, "normal_transverse_n", "inf", "Nonfinite"),
            (0, "fallback_n", -1., "fully refined"), (3, "wall_n", 3., "uncovered"),
            (1, "fallback_n", -4., "Fallback x"), (1, "wall_n", -2., "Strip wall x"),
            (1, "primary_n", 0., "Strip response x"),
            (0, "normal_transverse_n", 1., "Inconsistent transverse"),
            (2, "normal_transverse_n", -1., "Transverse response y"),
        ]:
            rows = [r.copy() for r in original]
            rows[index][HEADER.index(key)] = value
            with self.subTest(key=key), self.assertRaisesRegex(ValueError, message):
                check(rows)
        with self.assertRaisesRegex(ValueError, "schema"):
            check(original, HEADER[:-1])
        with self.assertRaisesRegex(ValueError, "Missing"):
            check(original[:-1])
        with self.assertRaisesRegex(ValueError, "Trailing"):
            check(original + original[:1])


if __name__ == "__main__":
    unittest.main()
