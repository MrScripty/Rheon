"""Synthetic paired interface measurements and direct face quadrature."""

from collections import Counter
import csv
from functools import lru_cache
import io
import math
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import bracket_moment as moment
from pressure_field import Bracket


@lru_cache
def paired_faces(n, slab=False):
    # Independent block starts in fine cells, from the X/Y and Z planes.
    xy, z = {
        32: (2, 4), 48: (4, 6), 64: (4, 8), 80: (6, 12),
        96: (8, 14), 112: (8, 16), 128: (10, 18),
    }[n]
    block = (range(xy, n-xy), range(n), range(n)) if slab else (
        range(xy, n-xy), range(xy, n-xy), range(z, n-z))
    bracket = Bracket(n, 0.)
    # Enumerate normal links, grouping repeated tangential overlaps.
    groups = [Counter(bracket.widths[d][i] for i in cells) for d, cells in enumerate(block)]
    faces = halves = ends = 0
    for d, line in enumerate(block):
        for a, na in groups[(d+1) % 3].items():
            for b, nb in groups[(d+2) % 3].items():
                areas = (a[0]*b[0], a[1]*b[1])
                wet = [10**6-areas[0]*x-areas[1]*y for x, y in bracket.widths[d]]
                periodic = slab and d != 0
                for k in range(line.start, line.stop + (0 if periodic else 1)):
                    if bracket.closed(d, k, areas):
                        continue
                    if not periodic and k in (line.start, line.stop):
                        ends += na*nb
                    else:
                        faces += na*nb
                        halves += na*nb*(wet[k-1]+wet[k])
    return faces, halves/(2*10**6*n**3), ends, ends/n**2


def fixture(n=32, backend="cpu-mg", passes=1, slab=False):
    faces, volume, ends, area = paired_faces(n, slab)
    rows = []
    modes = ("zero-mean", "cubic", "cycle") if slab else ("slope", "split", "moment")
    dt = .002 if slab else .001
    for index, mode in enumerate(modes):
        for step in range(1, 9 if slab else 4):
            uniform = -step/8
            shear = step/32
            pressure = uniform + (index+1)*step/16
            viscous = shear - step/64
            rows.append(dict(
                backend=backend, fine_n=n, passes=passes, gx_m_s2=-3.125,
                mode=mode, step=step, time_s=step*dt, dt_s=dt,
                uniform_pressure_x_n=uniform, uniform_viscous_x_n=shear,
                uniform_drag_x_n=uniform+shear, pressure_x_n=pressure,
                viscous_x_n=viscous, drag_x_n=pressure+viscous,
                interior_faces=faces, interior_volume_m3=volume,
                interior_rms_m_s=.01, interior_max_m_s=.02,
                interface_faces=ends, interface_area_m2=area,
                interface_rms_m_s=.02*step, interface_max_m_s=.05*step,
                uniform_step_s=.125*step, nested_step_s=.5+index/8,
            ))
    return rows


class BracketMomentTests(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)

    def write(self, rows, name="paired.csv"):
        path = self.folder/name
        with path.open("w", newline="") as stream:
            writer = csv.DictWriter(stream, fieldnames=rows[0].keys())
            writer.writeheader()
            writer.writerows(rows)
        return path

    def test_independent_weights_and_typed_rows_on_every_grid(self):
        for n in range(32, 129, 16):
            with self.subTest(n=n):
                rows = fixture(n)
                actual = moment.load(self.write(rows))
                self.assertEqual(actual, rows)
                for key, value in rows[0].items():
                    self.assertIs(type(actual[0][key]), type(value))

    def test_cli_preserves_increasing_differences_and_signed_input(self):
        paths = [self.write(fixture()), self.write(fixture(128, "cuda-mg", 32), "gpu.csv")]
        output = io.StringIO()
        with patch("sys.argv", ["bracket_moment", *map(str, paths)]), patch("sys.stdout", output):
            moment.main()
        summaries = list(csv.DictReader(io.StringIO(output.getvalue())))
        self.assertEqual([s["backend"] for s in summaries], ["cpu-mg"]*3+["cuda-mg"]*3)
        self.assertEqual([s["mode"] for s in summaries], ["slope", "split", "moment"]*2)
        for i, row in enumerate(summaries):
            self.assertEqual(float(row["gx_m_s2"]), -3.125)
            self.assertEqual(float(row["peak_abs_delta_pressure_x_n"]), 3*(1+i%3)/16)
            self.assertEqual(float(row["peak_abs_delta_viscous_x_n"]), 3/64)
            self.assertEqual(float(row["peak_abs_delta_drag_x_n"]), 3*(1+i%3)/16-3/64)
            self.assertAlmostEqual(float(row["peak_interface_max_m_s"]), .15)
            self.assertEqual(float(row["uniform_elapsed_s"]), .75)
            self.assertEqual(float(row["nested_elapsed_s"]), 1.5+3*(i%3)/8)

    def test_periodic_slab_uses_full_transverse_seam_masses(self):
        for n in range(32, 129, 16):
            rows = fixture(n, slab=True)
            self.assertEqual(moment.load(self.write(rows), periodic_slab=True), rows)
            self.assertEqual(rows[0]["interface_faces"], 2*n*n)
            self.assertEqual(rows[0]["interface_area_m2"], 2.)
        with self.assertRaisesRegex(ValueError, "Expected slope"):
            moment.load(self.write(rows))
        output = io.StringIO()
        with patch("sys.argv", ["bracket_moment", "--periodic-slab", str(self.write(rows))]), \
                patch("sys.stdout", output):
            moment.main()
        cases = list(csv.DictReader(io.StringIO(output.getvalue())))
        self.assertEqual([s["mode"] for s in cases], ["zero-mean", "cubic", "cycle"])
        self.assertEqual(float(cases[-1]["peak_abs_delta_drag_x_n"]), 8*(3/16-1/64))

    def test_slab_rejects_wrong_clock_seam_or_reference(self):
        for index, change, message in [
            (0, dict(interior_faces=100), "Incorrect bracket"),
            (0, dict(interface_area_m2=6.), "Incorrect bracket"),
            (7, dict(time_s=.015), "consecutive 2 ms"),
            (22, dict(uniform_step_s=9.), "Changed uniform reference"),
            (23, dict(mode="moment"), "Expected cycle step 8"),
        ]:
            rows = fixture(slab=True)
            rows[index].update(change)
            with self.subTest(change=change), self.assertRaisesRegex(ValueError, message):
                moment.load(self.write(rows), periodic_slab=True)

    def test_inconsistent_controls_clock_uniform_reference_and_loads(self):
        for index, change, message in [
            (0, dict(backend="cuda"), "Unexpected backend"),
            (0, dict(fine_n=40), "Invalid fine_n"),
            (0, dict(passes=0), "Invalid fine_n or passes"),
            (0, dict(passes=33), "Invalid fine_n or passes"),
            (1, dict(passes=2), "Changed controls"),
            (1, dict(gx_m_s2=3.125), "Changed controls"),
            (3, dict(mode="moment"), "Expected split step 1"),
            (4, dict(step=3), "Expected split step 2"),
            (2, dict(dt_s=.002), "consecutive 1 ms"),
            (3, dict(time_s=.004), "consecutive 1 ms"),
            (5, dict(uniform_step_s=-.01), "positive elapsed"),
            (2, dict(nested_step_s=0), "positive elapsed"),
            (7, dict(uniform_step_s=.8), "Changed uniform reference at step 2"),
            (5, dict(uniform_pressure_x_n=1., uniform_drag_x_n=1.+3/32), "Changed uniform reference"),
            (2, dict(uniform_drag_x_n=.3), "Inconsistent uniform_drag_x_n"),
            (5, dict(pressure_x_n=-.75), "Inconsistent drag_x_n"),
            (3, dict(gx_m_s2=math.inf), "Nonfinite gx_m_s2"),
            (7, dict(drag_x_n=math.nan), "Nonfinite drag_x_n"),
            (0, dict(interface_faces=4256.5), "integer for interface_faces"),
            (1, dict(interface_area_m2=.01), "Changed controls or paired grid"),
            (4, dict(interior_rms_m_s=-.001), "Invalid interior RMS"),
            (1, dict(interface_max_m_s=.01), "Invalid interface RMS"),
        ]:
            rows = fixture()
            rows[index].update(change)
            with self.subTest(change=change), self.assertRaisesRegex(ValueError, message):
                moment.load(self.write(rows))

    def test_consistently_wrong_counts_and_weights_are_detected(self):
        for key in ("interior_faces", "interior_volume_m3", "interface_faces", "interface_area_m2"):
            rows = fixture()
            for row in rows:
                row[key] += 1 if key.endswith("_faces") else 1/32**3
            with self.subTest(key=key), self.assertRaisesRegex(ValueError, "Incorrect bracket "+key):
                moment.load(self.write(rows))

    def test_schema_group_completion_and_no_partial_cli_output(self):
        first = self.write(fixture())
        truncated = self.write(fixture()[:-1], "truncated.csv")
        output, error = io.StringIO(), io.StringIO()
        with patch("sys.argv", ["bracket_moment", str(first), str(truncated)]), \
                patch("sys.stdout", output), patch("sys.stderr", error), self.assertRaises(SystemExit) as status:
            moment.main()
        self.assertEqual(status.exception.code, 2)
        self.assertIn("complete moment step 3", error.getvalue())
        self.assertEqual(output.getvalue(), "")
        with self.assertRaisesRegex(ValueError, "trailing interface row"):
            moment.load(self.write(fixture()*2))
        first.write_text("backend,fine_n,passes\n")
        with self.assertRaisesRegex(ValueError, "CSV header"):
            moment.load(first)


if __name__ == "__main__":
    unittest.main()
