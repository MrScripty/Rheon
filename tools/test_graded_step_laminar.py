"""Independent manufactured pressure, momentum, flux and CSV controls."""

from contextlib import redirect_stderr, redirect_stdout
import csv
import io
from math import fsum
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from backstep_laminar import HEADER, wet_cells
import graded_step_laminar as study


class Reference(unittest.TestCase):
    def test_bilinear_pressure_from_boundary_sources(self):
        # p=(4-x)(2+y) is harmonic, with zero trace at the outlet. Only
        # the pressure gradient on prescribed faces supplies sources.
        n = 8
        for grading in (0, 1):
            g = study.Grid(n, grading)
            expected, rhs = {}, {}
            for i, j in wet_cells(n):
                x = (i + 0.5) / n
                y = g.centre[j]
                expected[i, j] = (4 - x) * (2 + y)
                left = i == 0 or (i == n and j < n)
                bottom = j == (n if i < n else 0)
                top = j == 2 * n - 1
                rhs[i, j] = left * g.h[j] * (2 + y) + (top - bottom) * (4 - x) / n
            values = study.pressure(g, rhs)
            for face, p in values.items():
                self.assertAlmostEqual(p, expected[face], delta=2e-12)
            fx, fy = study.pressure_force(g, values)
            self.assertAlmostEqual(fx, -7.5, delta=2e-12)
            self.assertAlmostEqual(fy, -10.5, delta=2e-12)

    def test_graded_lip_velocity_balances_and_wall_integrals(self):
        g = study.Grid(4, 1)
        dt, nu = 0.004, 0.01
        du, dv, sx, sy = study.predictor(g, dt, 1, nu)

        def u(i, j):
            return g.speed[j] + dt * du[i, j]

        def v(i, j):
            return dt * dv[i, j]

        self.assertEqual(g.h[4], 7 / 64)
        self.assertEqual(g.h[7], 25 / 64)
        self.assertEqual(du[0, 4], 0.0)
        self.assertEqual(du[4, 3], 0.0)
        self.assertEqual(du[16, 6], 0.0)
        self.assertAlmostEqual(
            u(16, 7), g.speed[7] / (1 + 2 * nu * dt / (25 / 64) ** 2)
        )
        # Horizontal balance over the ledge and the half panel at the lip.
        for i, panel in [(3, 1), (4, 0.5)]:
            lower = 2 * panel * nu * u(i, 4) / (7 / 64)
            upper = nu * (u(i, 5) - u(i, 4)) / (10 / 64)
            self.assertAlmostEqual((7 / 64) * du[i, 4], upper - lower, delta=1e-15)
        # The corner lacks its left mixed strain. The V dual on the
        # riser sees a wall only below the ledge, half its thickness.
        lateral = nu * (u(5, 4) - u(5, 3)) / 0.25
        normal = 2 * nu * (v(4, 5) + v(4, 3) - 2 * v(4, 4)) / (7 / 64)
        wall = nu * (7 / 64) * v(4, 4) / 0.25**2
        self.assertAlmostEqual(
            (7 / 64) * dv[4, 4], lateral + normal - wall, delta=1e-15
        )
        # Independently integrate on primal panels via their endpoints.
        ledge = fsum(0.25 * (u(i, 4) + u(i + 1, 4)) for i in range(4))
        riser = fsum(g.h[j] * (v(4, j) + v(4, j + 1)) for j in range(4))
        self.assertAlmostEqual(sx, nu * ledge / (7 / 64), delta=1e-15)
        self.assertAlmostEqual(sy, nu * riser / 0.25, delta=1e-18)
        self.assertGreater(sy, 0)

    def test_channel_discharge_at_every_section(self):
        for n in (4, 8, 16):
            for grading in (0, 1):
                g = study.Grid(n, grading)
                result = study.reference(g, 0.025 / n, 1, 0.01)
                self.assertEqual(len(result.p), 7 * n * n)
                self.assertLess(study.max_divergence(g, result), 1e-13)
                # On each interval the parabolic midpoint rule adds h³/3.
                flux = 2 / 3 + fsum(w**3 / 3 for w in g.h[n:])
                for i in range(4 * n + 1):
                    total = fsum(w * result.u.get((i, j), 0) for j, w in enumerate(g.h))
                    self.assertAlmostEqual(total, flux, delta=2e-14)


def rows(dt):
    s = study.reference(study.Grid(4, 1), dt, 1, 0.01)
    metadata = [4, dt, 1, 0.01, s.pressure_x, s.pressure_y, s.shear_x, s.shear_y]
    return [
        metadata + [i, j, s.u[i, j], s.u[i + 1, j], s.v[i, j], s.v[i, j + 1], value]
        for (i, j), value in s.p.items()
    ]


def write(path, records):
    with path.open("w", newline="") as stream:
        writer = csv.writer(stream)
        writer.writerow(HEADER)
        writer.writerows(records)


class Comparison(unittest.TestCase):
    def test_actual_dt_and_detectable_field_and_load_changes(self):
        with TemporaryDirectory() as tmp:
            one, two = Path(tmp) / "clean.csv", Path(tmp) / "changed.csv"
            write(one, rows(0.003))
            changed = rows(0.025 / 4)
            for row in changed:
                row[4] += 0.03
                row[5] -= 0.04
                row[6] -= 0.005
                row[7] += 0.012
            changed[0][-1] += 0.02
            changed[-1][11] -= 0.001
            changed[-1][13] += 0.002
            write(two, changed)
            out = io.StringIO()
            with redirect_stdout(out):
                study.main(["--grading", "1", str(one), str(two)])
            clean, bad = csv.DictReader(io.StringIO(out.getvalue()))
            self.assertEqual(float(clean["dt"]), 0.003)
            self.assertEqual(float(bad["dt"]), 0.025 / 4)
            self.assertEqual(float(clean["h_lip_m"]), 7 / 64)
            for key, error in [
                ("pressure_max_error_pa", 0.02),
                ("u_max_error_m_s", 0.001),
                ("v_max_error_m_s", 0.002),
                ("pressure_force_error_n", 0.05),
                ("shear_force_error_n", 0.013),
            ]:
                self.assertEqual(float(clean[key]), 0.0)
                self.assertAlmostEqual(float(bad[key]), error)
            for key in ("velocity_increment_relative_l2", "pressure_relative_l2"):
                self.assertEqual(float(clean[key]), 0.0)
                self.assertGreater(float(bad[key]), 0.0)
            self.assertGreater(study.compare(one, 0)["u_max_error_m_s"], 0.1)

    def test_invalid_grading_or_incomplete_snapshot_produces_no_csv(self):
        with TemporaryDirectory() as tmp:
            one, two = Path(tmp) / "complete.csv", Path(tmp) / "missing.csv"
            records = rows(0.002)
            write(one, records)
            write(two, records[:-1])
            for grading in ("0", "2"):
                with (
                    redirect_stdout(io.StringIO()) as output,
                    redirect_stderr(io.StringIO()),
                ):
                    with self.assertRaises(SystemExit) as failure:
                        study.main(["--grading", grading, str(one), str(two)])
                self.assertEqual(failure.exception.code, 2)
                self.assertEqual(output.getvalue(), "")


if __name__ == "__main__":
    unittest.main()
