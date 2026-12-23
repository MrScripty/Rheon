"""Signed stage errors on uniform and half-domain nested vortex grids."""

import csv
import io
import math
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import vortex_rates as rates


def fixture(n=24, mode="combined", speed=-.25):
    # Emit exterior coarse cells before the fine slab. Each component
    # has constant signed errors on its plane, so its RMS is the magnitude.
    if mode == "uniform":
        grids = [(n, range(n))]
    else:
        grids = [(n//2, range(n//8)), (n//2, range(3*n//8, n//2)), (n, range(n//4, 3*n//4))]
    rows = []
    for edge, cells in grids:
        for i in cells:
            x = (i+.5)/edge
            width = 1/edge
            band = any(abs(x-center) < 2/n for center in (.25, .75))
            scale = 2. if band else .5
            for axis, values in [("x", (3, 1, -2)), ("y", (-2, 1, -3)), ("z", (0, 0, 0))]:
                a, v, p = (value*scale for value in values)
                rows.append(dict(
                    backend="cpu-mg" if mode == "uniform" else "cuda-mg", n=n, steps=129,
                    mode=mode, passes=0 if mode == "uniform" else 2, speed_m_s=speed,
                    dt_s=1/(16*129), x_m=x, dx_m=width, axis=axis, advection=abs(a),
                    viscosity=abs(v), pressure=abs(p), total=abs(a+v+p), av=a*v, ap=a*p,
                    vp=v*p, peak=abs(a+v+p),
                ))
    return rows


class VortexRatesTests(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)

    def write(self, rows, name="rates.csv"):
        path = self.folder/name
        with path.open("w", newline="") as stream:
            writer = csv.DictWriter(stream, fieldnames=rows[0].keys())
            writer.writeheader()
            writer.writerows(rows)
        return path

    def test_sorted_planes_vector_norms_and_signed_cross_terms(self):
        # Eight of the 24 fine-cell widths lie in the bands.
        # The resulting mean of the squared scale is 4/3 + 1/6.
        for mode in ("uniform", "slope", "split", "moment", "zero-mean",
                     "damped", "affine", "cubic", "combined", "skew", "cycle", "span", "matched"):
            with self.subTest(mode=mode):
                raw = fixture(mode=mode)
                rows = rates.load(self.write(raw[::-1]))
                self.assertEqual(rows, sorted(raw, key=lambda r: (r["x_m"], r["axis"])))
                reports = rates.summarize(rows)
                self.assertEqual([r["mode"] for r in reports], [mode]*4)
                self.assertEqual([r["axis"] for r in reports], ["x", "y", "z", "all"])
                x, y, z, vector = reports
                self.assertAlmostEqual(x["total"], math.sqrt(6))
                self.assertAlmostEqual(y["total"], math.sqrt(24))
                self.assertAlmostEqual(x["ap"], -9.)
                self.assertAlmostEqual(y["ap"], 9.)
                for key in ("near_fraction", "near_total", "far_total", "peak"):
                    self.assertEqual(z[key], 0.)
                for key, value in dict(
                    advection=math.sqrt(19.5), viscosity=math.sqrt(3.), pressure=math.sqrt(19.5),
                    total=math.sqrt(30), av=1.5, ap=0., vp=-7.5, peak=8., near_fraction=8/9,
                    near_total=math.sqrt(80), far_total=math.sqrt(5),
                ).items():
                    self.assertAlmostEqual(vector[key], value, places=13, msg=key)

    def test_nonbinary_tiling_cancellation_and_near_zero_components(self):
        rows = fixture(56, "cubic", 0.)
        for k, r in enumerate(rows):
            r["x_m"] = math.nextafter(r["x_m"], k % 2)
            r["dx_m"] = math.nextafter(r["dx_m"], 1.)
            if r["axis"] == "x":
                r.update(advection=.3, viscosity=0., pressure=.3, total=1e-15,
                         av=0., ap=-.09, vp=0., peak=2e-15)
            if r["axis"] == "z":
                r.update(pressure=1e-14, total=1e-14, peak=4e-14)
        ordered = rates.load(self.write(rows))
        self.assertEqual([r["axis"] for r in ordered[:3]], ["x", "y", "z"])
        x, _, z, _ = rates.summarize(ordered)
        self.assertAlmostEqual(x["near_fraction"], 8/56, places=14)
        self.assertAlmostEqual(z["far_total"], 1e-14, places=27)

    def test_inconsistent_metadata_coverage_and_statistics(self):
        for index, change, reason in [
            (0, dict(mode="other"), "Unknown backend or mode"),
            (0, dict(backend="gpu"), "Unknown backend or mode"),
            (0, dict(n=17), "grid or step count"),
            (0, dict(steps=4097), "grid or step count"),
            (0, dict(passes=0), "pass count"),
            (0, dict(passes=1.5), "integer for passes"),
            (0, dict(speed_m_s=.1), "translation speed"),
            (0, dict(dt_s=.001), "nominal timestep"),
            (1, dict(speed_m_s=.25), "Changed run controls"),
            (1, dict(mode="cycle"), "Changed run controls"),
            (1, dict(mode="matched"), "Changed run controls"),
            (0, dict(axis="a"), "Unknown acceleration axis"),
            (1, dict(axis="z"), "Expected y plane"),
            (0, dict(x_m=.125), "Expected x plane"),
            (3, dict(dx_m=1/24), "width"),
            (0, dict(total=math.nan), "Nonfinite total"),
            (0, dict(vp=math.inf), "Nonfinite vp"),
            (0, dict(viscosity=-.1), "Negative acceleration"),
            (0, dict(peak=.2), "RMS and peak"),
            (0, dict(peak=100.), "RMS and peak"),
            (0, dict(av=-1.), "Cauchy bound"),
            (0, dict(advection=1., viscosity=1., pressure=1., av=.75, ap=.75, vp=-.75,
                     total=math.sqrt(4.5), peak=3.), "three-stage cross moments"),
            (0, dict(total=.9), "variance does not close"),
        ]:
            rows = fixture()
            rows[index].update(change)
            with self.subTest(change=change), self.assertRaisesRegex(ValueError, reason):
                rates.load(self.write(rows))

    def test_cli_file_order_and_no_partial_table_on_truncation(self):
        paths = [self.write(fixture(16, "uniform", .25)), self.write(fixture(256), "fine.csv")]
        args = ["vortex_rates", *map(str, paths)]
        output = io.StringIO()
        with patch("sys.argv", args), patch("sys.stdout", output):
            rates.main()
        reports = list(csv.DictReader(io.StringIO(output.getvalue())))
        self.assertEqual([r["n"] for r in reports], ["16"]*4+["256"]*4)
        self.assertEqual([r["axis"] for r in reports], ["x", "y", "z", "all"]*2)
        self.write(fixture()[:-1], "fine.csv")
        output, error = io.StringIO(), io.StringIO()
        with patch("sys.argv", args), patch("sys.stdout", output), patch("sys.stderr", error), \
                self.assertRaises(SystemExit) as status:
            rates.main()
        self.assertEqual(status.exception.code, 2)
        self.assertIn("Incorrect acceleration row count", error.getvalue())
        self.assertEqual(output.getvalue(), "")
        paths[0].write_text("backend,n,mode\n")
        with self.assertRaisesRegex(ValueError, "CSV header"):
            rates.load(paths[0])


if __name__ == "__main__":
    unittest.main()
