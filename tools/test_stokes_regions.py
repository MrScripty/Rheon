"""Check regional shear attribution on constant-stress synthetic patches."""

import csv
from fractions import Fraction as Q
from functools import lru_cache
import io
import math
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import stokes_regions as regions
from stokes_wall import derivative, evaluate, polynomial, primitive


@lru_cache
def analytic(offset):
    """Integrate the polynomial Laplacian over two rectangular solids.

    All tangential factors vanish at both endpoints together with their
    first derivatives, so only pure third derivatives contribute.
    """
    x = [Q(i, 100) + offset for i in (21, 42, 79)]
    y = [Q(i, 100) for i in (21, 42, 79)]
    z = [Q(28, 100), Q(72, 100)]
    factors = [polynomial([0, *(r * 100 for r in roots), 100]) for roots in (x, y, z)]
    values = [Q(0)] * 3
    for box in ((x[:2], y[::2], z), (x[1:], y[:2], z)):
        for d in range(3):
            value = 1
            for j, (lo, hi) in enumerate(box):
                f = factors[j]
                g = derivative(derivative(f)) if j == d else primitive(f)
                value *= evaluate(g, hi) - evaluate(g, lo)
            values[d] += value
    a, b, c = [float(v * 60_000_000) for v in values]
    return b + 0.6 * c, 0.8 * c - a, -0.6 * a - 0.8 * b


def cycle(method="donor", shift=0, steps=4, backend="cpu-mg"):
    rows = []
    faces = {
        "x-high": (0.0924, (0, -1, -0.6)),
        "x-low": (0.2552, (0, 1, 0.6)),
        "x-notch": (0.1628, (0, -1, -0.6)),
        "y-high": (0.0924, (1, 0, -0.8)),
        "y-low": (0.2552, (-1, 0, 0.8)),
        "y-notch": (0.1628, (1, 0, -0.8)),
        "z-high": (0.1995, (0.6, 0.8, 0)),
        "z-low": (0.1995, (-0.6, -0.8, 0)),
    }
    target = analytic(Q(shift) / 32)
    start = 0
    for i in range(1, steps + 1):
        a = 0 if (2 * i) % steps == 0 else math.sin(2 * math.pi * i / steps)
        groups = []
        for face, (full, direction) in faces.items():
            for region, fraction in (("edge", 0.2), ("flat", 0.8)):
                area = full * fraction
                stress = 1e-5 if face.endswith("low") else 2e-5
                scale = area * stress**2
                row = dict(
                    backend=backend,
                    n=32,
                    shift_cells=shift,
                    steps=steps,
                    method=method,
                    step=i,
                    face=face,
                    region=region,
                    patches=math.ceil(area * 1200),
                    area_m2=area,
                    stencil_m2=area / 2 if method in ("average", "planar") else 0,
                    unit_pa2_m2=scale,
                    operator_pa2_m2=scale / 4,
                    input_pa2_m2=a * a * scale / 16,
                    cross_pa2_m2=-a * a * scale / 8,
                    error_pa2_m2=a * a * scale / 16,
                    peak_pa=abs(a) * stress / 4,
                    applied_pa2_m2=start * start * scale / 16,
                )
                for name, value in (
                    ("unit", 1),
                    ("operator", 1.5),
                    ("endpoint", 1.25 * a),
                    ("applied", 0.75 * start),
                ):
                    for d, v in zip("xyz", direction, strict=True):
                        row[f"{name}_{d}_n"] = (
                            value * stress * area * v / math.hypot(*direction)
                        )
                for d, v in zip("xyz", target, strict=True):
                    row[f"analytic_{d}_n"] = v
                groups.append(row)
        for d in "xyz":
            load = sum(r[f"applied_{d}_n"] for r in groups)
            for r in groups:
                r[f"reaction_{d}_n"] = load
        rows.extend(groups)
        start = a
    return rows


class RegionTests(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)

    def write(self, rows, name="regions.csv"):
        path = self.root / name
        with path.open("w", newline="") as file:
            writer = csv.DictWriter(file, rows[0].keys())
            writer.writeheader()
            writer.writerows(rows)
        return path

    def test_surface_quadrature_against_rational_volume_integral(self):
        for n, shift in ((32, -0.5), (64, 0), (128, 0.25), (164, 0.5)):
            areas, force = regions.geometry(n, shift)
            self.assertAlmostEqual(sum(areas.values()), 1.4198)
            self.assertLess(math.dist(force, analytic(Q(shift) / n)), 1e-19)

    def test_signed_reductions_and_start_force(self):
        primary = cycle()
        paths = [
            self.write(primary),
            self.write(cycle("planar", 0.25, 7, "cuda-mg"), "planar.csv"),
            self.write(cycle("average", -0.5, 8), "average.csv"),
            self.write(cycle("centered"), "centered.csv"),
        ]
        rows = regions.audit(paths)
        self.assertEqual(len(rows), 16 * (4 + 7 + 8 + 4))
        results = regions.summaries(rows)
        self.assertEqual(len(results), 4)
        for result in results:
            self.assertEqual(tuple(result), regions.SUMMARY)
            self.assertAlmostEqual(result["area_m2"], 1.4198)
            stencil = 0.7099 if result["method"] in ("planar", "average") else 0
            self.assertAlmostEqual(result["stencil_m2"], stencil)
            self.assertAlmostEqual(result["unit_rms_pa"], math.sqrt(2.5) * 1e-5)
            self.assertAlmostEqual(result["operator_pct"], 50)
            self.assertAlmostEqual(result["input_pct"], 25)
            self.assertAlmostEqual(result["cross_pct2"], -2500)
            self.assertAlmostEqual(result["error_pct"], 25)
            self.assertAlmostEqual(result["applied_pct"], 25)
            self.assertLess(result["reaction_defect_n"], 1e-19)
        self.assertAlmostEqual(results[0]["peak_pa"], 5e-6)
        diff = [
            primary[16][f"reaction_{d}_n"] - primary[16][f"analytic_{d}_n"]
            for d in "xyz"
        ]
        self.assertAlmostEqual(
            results[0]["applied_force_rms_n"],
            math.hypot(*diff) / math.sqrt(2),
            delta=1e-20,
        )

    def test_invalid_region(self):
        for index, key, value, reason in (
            (0, "backend", "cuda", "Unknown pressure backend"),
            (0, "method", "strip", "Unknown embedded wall method"),
            (0, "n", 31, "Invalid grid edge"),
            (0, "steps", 4097, "Invalid cycle length"),
            (0, "patches", 0, "Invalid patch count"),
            (0, "step", "1.0", "Malformed step"),
            (0, "area_m2", "NaN", "Nonfinite area_m2"),
            (0, "shift_cells", "1_0", "Malformed shift_cells"),
            (1, "region", "edge", "Missing, repeated or out-of-order region"),
            (1, "method", "centered", "Changed backend, grid, shift, steps or method"),
            (0, "area_m2", 0, "Invalid area for patch count"),
            (1, "area_m2", 0.075, "Edge and flat areas do not cover face"),
            (0, "stencil_m2", 0.01, "Invalid stencil area"),
            (0, "operator_pa2_m2", -1, "Invalid integrated square or peak"),
            (0, "cross_pa2_m2", 1, "Cross term exceeds"),
            (0, "input_pa2_m2", 1, "Operator and input squares"),
            (0, "peak_pa", 0, "Inconsistent peak shear error"),
            (0, "endpoint_x_n", 1, "Non-tangential shear"),
            (0, "unit_y_n", 1, "Wrong unit shear direction"),
            (0, "endpoint_y_n", 1, "Inconsistent input force"),
            (0, "applied_pa2_m2", 1, "Applied stress must start from rest"),
            (0, "analytic_x_n", 0, "Wrong analytical shear integral"),
            (16, "patches", 200, "Changed fixed patches"),
            (17, "reaction_y_n", 1, "Changed reaction within interval"),
            (16, "applied_pa2_m2", 0, "Inconsistent applied force"),
        ):
            with self.subTest(index=index, key=key, value=value):
                rows = cycle()
                rows[index][key] = value
                with self.assertRaisesRegex(ValueError, f"line {index + 2} — {reason}"):
                    regions.audit([self.write(rows)])

    def test_correlated_signed_error_and_reaction(self):
        rows = cycle()
        # Flip the cross term and adjust both scalar norms so the
        # energy identity still closes, keeping forces unchanged.
        rows[0]["cross_pa2_m2"] *= -1
        rows[0]["error_pa2_m2"] *= 9
        rows[0]["peak_pa"] *= 3
        with self.assertRaisesRegex(ValueError, "line 2 — Cross term disagrees"):
            regions.audit([self.write(rows)])
        rows = cycle()
        for r in rows[16:32]:
            r["reaction_x_n"] += 1e-12
        with self.assertRaisesRegex(
            ValueError, "line 33 — Applied forces do not give wall reaction"
        ):
            regions.audit([self.write(rows)])

    def test_incomplete_duplicate_and_trailing(self):
        rows = cycle()
        with self.assertRaisesRegex(ValueError, "Incomplete shear region cycle"):
            regions.audit([self.write(rows[:-1])])
        with self.assertRaisesRegex(
            ValueError, "line 66 — Missing, repeated or out-of-order region"
        ):
            regions.audit([self.write(rows + rows[:1])])
        path = self.write(rows)
        with self.assertRaisesRegex(ValueError, "Duplicate shear region run"):
            regions.audit([path, path])

    def test_cli_rejects_bad_header_before_emitting_any_rows(self):
        valid = self.write(cycle())
        bad = self.root / "bad.csv"
        bad.write_text(valid.read_text().replace("operator_x_n", "operator_y_n"))
        out, err = io.StringIO(), io.StringIO()
        with (
            patch("sys.argv", ["stokes_regions.py", str(valid), str(bad)]),
            patch("sys.stdout", out),
            patch("sys.stderr", err),
            self.assertRaises(SystemExit) as failure,
        ):
            regions.main()
        self.assertEqual(failure.exception.code, 2)
        self.assertEqual(out.getvalue(), "")
        self.assertIn("bad.csv line 1 — Invalid shear region header", err.getvalue())


if __name__ == "__main__":
    unittest.main()
