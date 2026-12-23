"""Signed covariance, shear balances, physical sampling and exact run clocks."""

from contextlib import redirect_stderr, redirect_stdout
import csv
import io
import math
from pathlib import Path
import tempfile
from types import SimpleNamespace as Point
import unittest
from unittest.mock import patch

import graded_shear_compare as shear
from test_graded_backstep_compare import EDGES, reference, write
from test_graded_transport_compare import fixture


HEIGHTS = [0.25 * i for i in range(1, 25)] + [8.75]


def populate(root, tag="base", samples=4, changed=()):
    for mode in ("donor", "limited"):
        directory = root / mode / tag
        fixture(directory, mode, samples=samples, change_dt=mode in changed)
        rows = []
        for t in range(1, samples + 1):
            sign = 1 if t % 2 else -1
            for x in (1, 4, 6, 10):
                for j, y in enumerate(EDGES[1:-1], start=1):
                    # Mean modeled stress deliberately differs from the product
                    # of the mean viscosity and the two mean velocity gradients.
                    nu = 0.01
                    molecular = 1 / 36000
                    bias = (1 if mode == "donor" else -1) + (t > 2)
                    modeled = (x + y + bias + sign) / 1024
                    advective = x + y + sign
                    rows.append(
                        (
                            3 * t,
                            t,
                            x,
                            j,
                            y,
                            y + 1,
                            -y,
                            nu,
                            molecular,
                            modeled,
                            molecular + modeled,
                            advective,
                            advective - 0.125 + sign,
                        )
                    )
        write(directory / "shear.csv", shear.SHEAR, rows)


class ShearTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.ref = reference()
        for x in self.ref.profiles:
            self.ref.profiles[x] = [
                Point(y=y, u=0, v=0, uv=-(x + y) / 1024)
                for y in (0.125, 0.15, 0.2, *HEIGHTS)
            ]

    def cli(self, *args):
        with patch.object(shear.backstep_reference, "load", return_value=self.ref):
            shear.main(["ref", str(self.root), *args])

    def output(self, *args):
        stream = io.StringIO()
        with redirect_stdout(stream):
            self.cli(*args)
        return list(csv.DictReader(io.StringIO(stream.getvalue())))

    def rejected(self, error, *args):
        out, err = io.StringIO(), io.StringIO()
        with redirect_stderr(err), redirect_stdout(out), self.assertRaises(SystemExit):
            self.cli("--window", "2", *args)
        self.assertEqual(out.getvalue(), "")
        self.assertIn(error, err.getvalue())

    def test_signed_covariance_and_separate_transport_norms(self):
        populate(self.root)
        rows = self.output("--window", "2")
        self.assertEqual(len(rows), 16)
        for row in rows:
            x = int(row["x"])
            start = int(row["first_time"])
            self.assertIn(start, (1, 3))
            self.assertEqual(int(row["last_time"]), start + 1)
            self.assertEqual(row["count"], "25")
            delta = (1 if row["mode"] == "donor" else -1) + (start == 3)
            measured = [-(x + y) / 1024 for y in HEIGHTS]
            modeled = [m - delta / 1024 for m in measured]
            self.assertAlmostEqual(float(row["uv_bias"]), -delta / 1024)
            self.assertAlmostEqual(float(row["uv_rmse"]), abs(delta) / 1024)
            for key, values in (("measured", measured), ("modeled", modeled)):
                self.assertAlmostEqual(
                    float(row[key + "_uv_rms"]), math.hypot(*values) / 5
                )
                self.assertAlmostEqual(float(row[key + "_uv_peak"]), values[-1])
                self.assertEqual(float(row[key + "_peak_y"]), 8.75)
            self.assertAlmostEqual(float(row["molecular_rms_pa"]), 1 / 36000)
            self.assertAlmostEqual(float(row["numerical_rms_pa"]), 0.125)

    def test_default_points_true_edges_and_no_extrapolation(self):
        populate(self.root, samples=40)
        rows = self.output("--points")
        self.assertEqual(len(rows), 200)
        first = rows[0]
        self.assertEqual(first["last_time"], "40")
        self.assertEqual(first["y"], "0.25")
        self.assertAlmostEqual(float(first["du_dy_s"]), 1.25)
        self.assertAlmostEqual(float(first["dv_dx_s"]), -0.25)
        self.assertAlmostEqual(float(first["nu_t_m2_s"]), 0.01)
        self.assertAlmostEqual(float(first["measured_uv"]), -1.25 / 1024)
        self.assertAlmostEqual(float(first["modeled_uv"]), -(1.25 + 1 + 38 / 40) / 1024)
        self.assertAlmostEqual(float(first["uv_error"]), -(1 + 38 / 40) / 1024)
        self.assertAlmostEqual(float(first["numerical_pa"]), -0.125)
        with self.assertRaisesRegex(ValueError, "Uncovered"):
            shear.sample(self.ref.profiles[1], [0.5, 8.75], [[0.0] * 9] * 2)

    def test_band_uses_whole_layers_and_signed_stresses_on_exact_faces(self):
        populate(self.root)
        # A piecewise linear hat on [.5,1.25] has area 3/8. Both
        # endpoints have zero speed. The solver has two unequal layers.
        for points in self.ref.profiles.values():
            for p in points:
                p.u = float(p.y == 0.75) + 0.5 * float(p.y == 1.0)
        rows = self.output("--window", "2", "--band", ".5", "1.25")
        self.assertEqual(len(rows), 16)
        for row in rows:
            x = int(row["x"])
            self.assertEqual(row["layers"], "2")
            expected = (x + 1) * 0.875 + x
            self.assertAlmostEqual(float(row["u"]), expected)
            self.assertAlmostEqual(float(row["measured_u"]), 0.5)
            self.assertAlmostEqual(float(row["u_error"]), expected - 0.5)
            delta = (1 if row["mode"] == "donor" else -1) + (row["first_time"] == "3")
            for label, y in (("low", 0.5), ("high", 1.25)):
                self.assertEqual(float(row["y_" + label]), y)
                self.assertAlmostEqual(
                    float(row["measured_uv_" + label]), -(x + y) / 1024
                )
                self.assertAlmostEqual(
                    float(row["modeled_uv_" + label]), -(x + y + delta) / 1024
                )
                self.assertAlmostEqual(float(row["numerical_pa_" + label]), -0.125)

    def test_band_separates_mean_and_covariance_without_double_counting(self):
        populate(self.root)
        for points in self.ref.profiles.values():
            for p in points:
                p.u = 2 * p.y
                p.v = p.y - 1
        rows = self.output("--window", "2", "--band", ".5", "1.25")
        for row in rows:
            for side, y in (("low", 0.5), ("high", 1.25)):
                mean = 2 * y * (y - 1)
                uv = -(int(row["x"]) + y) / 1024
                self.assertAlmostEqual(
                    float(row["measured_mean_flux_pa_" + side]), mean
                )
                self.assertAlmostEqual(
                    float(row["measured_downward_pa_" + side]), -mean - uv
                )
                self.assertAlmostEqual(
                    float(row["computed_downward_pa_" + side]),
                    float(row["modeled_pa_" + side]) - int(row["x"]) - y,
                )

    def test_band_never_extrapolates_or_cuts_a_layer(self):
        populate(self.root)
        for limits in (
            (".25", "1"),
            (".5", ".5"),
            ("1", ".5"),
            ("nan", "1"),
            ("0", "1"),
        ):
            self.rejected("ordered interior", "--band", *limits)
        for points in self.ref.profiles.values():
            points.pop()
        self.rejected("Uncovered", "--band", "6", "8.75")
        self.rejected("not allowed", "--points", "--band", ".5", "1")

    def test_reject_different_substeps_inside_or_between_pairs(self):
        populate(self.root, changed=("limited",))
        self.rejected("mismatched donor and limited clocks")
        populate(self.root)
        populate(self.root, "z", changed=("donor", "limited"))
        self.rejected("Mismatched accepted time history")

    def test_scalar_methods_match_within_pairs_and_can_differ_across_cases(self):
        populate(self.root)
        populate(self.root, "trial")
        for mode in ("donor", "limited"):
            path = self.root / mode / "trial" / "scalar_transport.csv"
            path.write_text("x,y,z\nlimited,donor,donor\n")
        for options in ([], ["--points"]):
            rows = self.output("--window", "2", *options)
            self.assertEqual(
                {(r["case"], r["mode"], r["scalar_x"]) for r in rows},
                {
                    (name, mode, method)
                    for name, method in (("base", "donor"), ("trial", "limited"))
                    for mode in ("donor", "limited")
                },
            )
        path.unlink()
        self.rejected("Mismatched scalar transport")

    def test_every_face_and_snapshot_checked_before_output(self):
        populate(self.root)
        path = self.root / "limited" / "base" / "shear.csv"
        raw = path.read_text()
        header, *rows = csv.reader(io.StringIO(raw))
        for col, value, error in (
            (0, 4, "clock"),
            (1, 1, "clock"),
            (2, 4, "position"),
            (3, 3, "position"),
            (4, 1, "position"),
            (7, -1, "balance"),
            (8, 0, "balance"),
            (10, 0, "balance"),
            (11, "inf", "Nonfinite"),
            (12, "nan", "Nonfinite"),
        ):
            with self.subTest(col=col):
                saved = rows[-1][col]
                rows[-1][col] = value
                write(path, ",".join(header), rows)
                self.rejected(error)
                rows[-1][col] = saved
        # A middle snapshot's step must also match the accepted budget.
        rows[36][0] = 5
        write(path, ",".join(header), rows)
        self.rejected("clock")
        path.write_text("".join(raw.splitlines(keepends=True)[:-1]))
        self.rejected("Missing or malformed")
        path.write_text(raw + "extra\n")
        self.rejected("Extra shear")
        path.write_text(raw.replace("total_pa", "other"))
        self.rejected("Unexpected header")
        path.write_text(raw)
        path.with_name("transport.csv").unlink()
        self.rejected("transport.csv")


if __name__ == "__main__":
    unittest.main()
