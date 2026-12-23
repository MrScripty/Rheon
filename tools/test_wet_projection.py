"""Independent synthetic measurements for the wet pressure CSV audit."""

import csv
from functools import lru_cache
import io
import math
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from pressure_field import Bracket
import wet_projection as wet


G = (1.1, -.43, .61)
METHODS = ("mac", "prism", "adjoint", "spread6", "force6", "balanced6", "diagonal6", "distributed", "sqrt")


@lru_cache
def dimensions(n, shift):
    # Sum individual blocked halves and clip the exposed faces separately.
    bracket = Bracket(n, shift)
    blocked = bracket.reaction("affine")[1]
    cell = bracket.surface("affine")[0]
    return [(b, 1 - 1/n + f/g) for b, f, g in zip(blocked, cell, G, strict=True)]


def measurements(methods=METHODS, n=40, shift=-.4, backend="cpu-mg", ramp=False):
    # Integrate the flow gradient at the centroid of two disjoint arms.
    y = (.58*.315 + .37*.605) / .95
    x = (.58*.5 + .37*.315) / .95 + shift/n
    gradient = (1.1 + .7*x + .51*y - .14, -.43 + .51*x - .5*y + .18, .61 - .28*x + .36*y + .45)
    rows = []
    for case in (("ramp",) if ramp else ("hydro", "flow")):
        for method in methods:
            control = method in ("mac", "prism", "adjoint")
            outer = 13 if method in ("spread6", "force6", "balanced6") else 1
            recovered = case == "hydro" and method != "adjoint"
            unit = method in ("mac", "prism")
            error = 1e-13 if recovered else .001
            work = -2e-10 if case != "hydro" and method == "mac" else 0.
            row = dict(
                backend=backend, n=n, shift_cells=shift, case=case, method=method,
                outer=outer, inner=43, pressure_rms_pa=error, pressure_max_pa=error*3,
                speed_rms_m_s=error/10, speed_max_m_s=error, stored_rms_m_s=error/10,
                stored_max_m_s=error if control else 2*error, body_rms_m_s2=0. if control else .02,
                body_max_m_s2=0. if control else .1, divergence_s_inv=1e-10, residual_m3_s2=1e-13,
                lower_bound=1. if unit else .5, upper_bound=1. if unit else 2.,
                kinetic_j=0., loss_j=0., work_j=work, flux_work_j=0.,
                target_divergence_s_inv=0. if case == "hydro" else 1e-16,
            )
            for d, (blocked, prism) in enumerate(dimensions(n, shift)):
                axis = "xyz"[d]
                g = G[d] if case == "hydro" else gradient[d]
                exact = -.08778*g
                volume = .91222 - 1/n
                if method in ("mac", "adjoint"):
                    volume -= blocked
                elif method == "prism":
                    volume = prism
                row["loss_j"] += volume*g*g/40000
                end = -g*(1 - 1/n)
                force = end + volume*g if recovered else exact + (.003, -.004, .012)[d]
                cell = force if method in ("prism", "adjoint") else end + prism*g
                row[f"volume_{axis}_m3"] = volume
                row[f"impulse_{axis}_ns"] = (end-force)/100
                row[f"free_{axis}_n"] = end-force
                row[f"end_{axis}_n"] = end
                row[f"force_{axis}_n"] = force
                row[f"exact_{axis}_n"] = exact
                row[f"cell_{axis}_n"] = cell
                row[f"linear_{axis}_n"] = exact if recovered else exact + (.004, 0., .003)[d]
                row[f"quadratic_{axis}_n"] = exact if recovered else exact - (.0003, .0004, 0.)[d]
            row["kinetic_j"] = work - row["loss_j"]
            rows.append(row)
    return rows


class WetProjectionTests(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)

    def write(self, rows, name="run.csv"):
        path = self.folder/name
        with path.open("w", newline="") as stream:
            writer = csv.DictWriter(stream, fieldnames=measurements()[0].keys())
            writer.writeheader()
            writer.writerows(rows)
        return path

    def test_load_errors_and_mac_work_survive_multiple_files(self):
        paths = [self.write(measurements()), self.write(measurements(("force6",), 48, .17, "cuda-mg"), "gpu.csv")]
        output = io.StringIO()
        with patch("sys.argv", ["wet_projection", *map(str, paths)]), patch("sys.stdout", output):
            wet.main()
        rows = list(csv.DictReader(io.StringIO(output.getvalue())))
        self.assertEqual(len(rows), len(METHODS)*2 + 2)
        self.assertEqual([r["method"] for r in rows], [*METHODS, *METHODS, "force6", "force6"])
        self.assertEqual((rows[-1]["backend"], rows[-1]["shift_cells"]), ("cuda-mg", "0.17"))
        for row in rows:
            if row["case"] == "flow":
                self.assertAlmostEqual(float(row["force_error_l2_n"]), .013, places=13)
                self.assertAlmostEqual(float(row["linear_error_l2_n"]), .005, places=13)
                self.assertAlmostEqual(float(row["quadratic_error_l2_n"]), .0005, places=13)
                defect = -2e-10 if row["method"] == "mac" else 0.
                self.assertAlmostEqual(float(row["work_defect_j"]), defect, places=15)

    def test_aligned_geometry_and_disjoint_method_sets_share_one_run(self):
        for n, shift in [(80, .5), (100, 0.), (128, -.5)]:
            a = self.write(measurements(("mac", "prism"), n, shift))
            b = self.write(measurements(("adjoint", "distributed"), n, shift), "other.csv")
            self.assertEqual(len(wet.audit([a, b])), 8)

    def test_ramp_uses_flow_pressure_and_separate_files_at_highest_density(self):
        paired = self.write(measurements(METHODS, 164, .25))
        ramp = self.write(measurements(METHODS, 164, .25, ramp=True), "ramp.csv")
        rows = wet.audit([paired, ramp])
        count = len(METHODS)
        self.assertEqual([r["case"] for r in rows], ["hydro"]*count + ["flow"]*count + ["ramp"]*count)
        for flow, step in zip(rows[count:2*count], rows[2*count:], strict=True):
            self.assertEqual(flow["force_error_l2_n"], step["force_error_l2_n"])
            self.assertEqual(flow["outer"], step["outer"])

    def test_ramp_rejects_mixed_cases_and_wrong_pressure(self):
        ramp = measurements(("sqrt",), ramp=True)
        pair = measurements(("sqrt",))
        for rows, message in [
            (ramp + pair, "ramp in a separate file"),
            (pair[:1] + ramp, "ramp in a separate file"),
            ([dict(ramp[0], exact_x_n=pair[0]["exact_x_n"])], "x exact force"),
            ([dict(ramp[0], outer=2)], "one outer iteration"),
        ]:
            with self.subTest(message=message), self.assertRaisesRegex(ValueError, message):
                wet.audit([self.write(rows)])

    def test_duplicate_changed_and_incomplete_runs(self):
        rows = measurements(("prism", "spread6"))
        path = self.write(rows)
        with self.assertRaisesRegex(ValueError, "Duplicate projection"):
            wet.audit([path, path])
        for altered, message in [
            ([], "hydro and flow"), (rows[:-1], "hydro and flow"),
            (rows + [rows[0]], "Duplicate projection"),
            ([rows[0], dict(rows[1], shift_cells=.25)], "Changed backend"),
        ]:
            with self.subTest(message=message), self.assertRaisesRegex(ValueError, message):
                wet.audit([self.write(altered)])
        path.write_text("backend,n\n")
        with self.assertRaisesRegex(ValueError, "header"):
            wet.audit([path])
        path = self.write(rows)
        path.write_text(path.read_text() + "cpu-mg,40,-0.4\n")
        with self.assertRaisesRegex(ValueError, "complete wet projection row"):
            wet.audit([path])

    def test_invalid_rows_identify_the_failed_measurement(self):
        for method, i, changes, message in [
            ("mac", 0, dict(backend="cpu"), "backend"),
            ("prism", 0, dict(n=31), "grid edge"),
            ("sqrt", 0, dict(n=165), "grid edge"),
            ("mac", 0, dict(shift_cells=.51), "X shift"),
            ("spread6", 0, dict(method="spread4"), "case or method"),
            ("spread6", 0, dict(case="slip"), "case or method"),
            ("spread6", 0, dict(inner=1.2), "integer"),
            ("spread6", 0, dict(outer=61), "iteration count"),
            ("distributed", 0, dict(outer=2), "one outer iteration"),
            ("diagonal6", 1, dict(outer=2), "one outer iteration"),
            ("mac", 0, dict(inner=0), "iteration count"),
            ("force6", 1, dict(pressure_rms_pa=math.nan), "Nonfinite pressure"),
            ("force6", 1, dict(linear_y_n=math.inf), "Nonfinite linear"),
            ("force6", 1, dict(loss_j="1_0"), "Malformed loss"),
            ("force6", 1, dict(body_max_m_s2=.01), "body error"),
            ("mac", 1, dict(body_max_m_s2=.1), "control body error"),
            ("adjoint", 1, dict(stored_rms_m_s=0.), "control velocity"),
            ("mac", 0, dict(speed_rms_m_s=-1.), "speed error"),
            ("diagonal6", 0, dict(pressure_max_pa=.01), "Hydrostatic recovery"),
            ("distributed", 0, dict(lower_bound=0.), "pressure form bounds"),
            ("distributed", 1, dict(upper_bound=3.), "bounds changed"),
            ("force6", 1, dict(divergence_s_inv=2e-7), "Invalid divergence"),
            ("force6", 0, dict(target_divergence_s_inv=2e-11), "target divergence"),
            ("force6", 1, dict(divergence_s_inv=1e-16), "integrated residual"),
            ("adjoint", 1, dict(loss_j=-1.), "Negative projection loss"),
            ("force6", 1, dict(kinetic_j=0.), "kinetic energy"),
            ("spread6", 1, dict(flux_work_j=1e-6), "pressure work"),
            ("mac", 1, dict(flux_work_j=.1), "flux work"),
            ("spread6", 0, dict(kinetic_j=-.01, loss_j=.01), "hydrostatic projection loss"),
            ("prism", 0, dict(volume_x_m3=.2), "x volume"),
            ("force6", 1, dict(exact_y_n=.3), "y exact force"),
            ("distributed", 1, dict(impulse_z_ns=0.), "z impulse"),
            ("adjoint", 1, dict(force_x_n=0.), "x reaction"),
            ("adjoint", 1, dict(cell_z_n=0.), "z cell reaction"),
            ("mac", 0, dict(quadratic_x_n=0.), "x quadratic force"),
        ]:
            rows = measurements((method,))
            rows[i].update(changes)
            with self.subTest(changes=changes), self.assertRaisesRegex(ValueError, message):
                wet.audit([self.write(rows)])

    def test_invalid_last_file_produces_no_summary(self):
        first = self.write(measurements(("mac",)))
        last = self.write(measurements(("force6",))[:-1], "last.csv")
        out = io.StringIO()
        with patch("sys.argv", ["wet_projection", str(first), str(last)]), \
                patch("sys.stdout", out), patch("sys.stderr", io.StringIO()), \
                self.assertRaises(SystemExit) as exit_status:
            wet.main()
        self.assertEqual(exit_status.exception.code, 2)
        self.assertEqual(out.getvalue(), "")


if __name__ == "__main__":
    unittest.main()
