"""Synthetic hydrostatic ledgers and independent bracket geometry checks."""

import csv
from functools import lru_cache
import io
import math
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from pressure_field import Bracket
import pressure_split as split


@lru_cache
def volumes(n, shift):
    # Sum blocked halves by link. Infer aperture volumes separately from
    # integrated piecewise-constant loads on clipped exterior rectangles.
    bracket = Bracket(n, shift)
    blocked = bracket.reaction("affine")[1]
    cells = bracket.surface("affine")[0]
    return [(b, 1-1/n+f/g) for b, f, g in zip(blocked, cells, (1.1, -.43, .61), strict=True)]


def measurements(backend="cpu-mg", n=16, shift=.25):
    rows = []
    for case in ("hydro", "flow", "dynamic", "loaded", "matched"):
        study = case in ("dynamic", "loaded")
        for d, axis in enumerate("xyz"):
            blocked, flux = volumes(n, shift)[d]
            free = .91222 - 1/n - blocked
            dynamic = (.31, .22, -.16)[d] if case not in ("hydro", "flow") else 0.
            total = dynamic if case == "dynamic" else (1.1, -.43, .61)[d]
            head = total-dynamic
            exact = -.08778*total
            end = -total*(1-1/n) + (.0001 if study else 0.)
            linear = exact + ((.0003, -.0004, 0.)[d] if study else 0.)
            cell = end + flux*total + (.00025 if study else 0.)
            force = -head*free - dynamic*flux - (.00025 if study else 0.)
            # Nonzero directional dynamic work sums to zero. Gravity and
            # absolute defect retain the effect of unequal face measures.
            reduced = (3e-7, -4e-7, 1e-7)[d] if study else 0.
            body = (1e-7, -3e-7, 0.)[d] if case not in ("hydro", "dynamic") else 0.
            power = reduced-body
            correction = total**2 * free / 40000
            rows.append(dict(
                backend=backend, n=n, shift_cells=shift, case=case, axis=axis,
                iterations=0 if not dynamic else 17, divergence_s_inv=1e-12,
                pressure_rms_pa=.004 if study else 1e-14, speed_rms_m_s=.0001 if study else 1e-15,
                speed_max_m_s=.0005 if study else 1e-14,
                head_gradient_pa_m=head, dynamic_gradient_pa_m=dynamic,
                free_volume_m3=free, blocked_volume_m3=blocked, constrained_volume_m3=1/n,
                flux_volume_m3=flux, free_force_n=force, free_power_w=power,
                divergence_power_w=reduced, boundary_power_w=0., defect_power_w=-body,
                abs_defect_power_w=2*abs(body), gravity_force_n=head*free, gravity_power_w=body,
                potential_flux_power_w=0., dynamic_power_w=reduced, reaction_correction_n=(free-flux)*head,
                end_force_n=end, cell_force_n=cell, linear_force_n=linear,
                applied_force_n=end-force, exact_force_n=exact,
                kinetic_change_j=power/100-correction, correction_j=correction,
                head_shift_pressure_max_pa=5e-12 if case == "loaded" else 0.,
                head_shift_speed_max_m_s=3e-13 if case == "loaded" else 0.))
    return rows


class PressureSplitTests(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)

    def write(self, rows, name="run.csv"):
        path = self.folder/name
        with path.open("w", newline="") as stream:
            writer = csv.DictWriter(stream, fieldnames=rows[0].keys())
            writer.writeheader()
            writer.writerows(rows)
        return path

    def test_blocked_and_flux_volumes_include_coincident_and_partial_planes(self):
        for n, shift in [(16, -.36), (16, .28), (32, .25), (100, 0.)]:
            with self.subTest(n=n, shift=shift):
                for got, expected in zip(split.geometry(n, shift), volumes(n, shift), strict=True):
                    for a, b in zip(got, expected, strict=True):
                        self.assertAlmostEqual(a, b, places=13)

    def test_cli_preserves_case_order_signed_work_and_total_force_norms(self):
        raw = measurements()
        paths = [self.write(raw), self.write(measurements("cuda-mg", 32, -.75), "gpu.csv")]
        output = io.StringIO()
        with patch("sys.argv", ["pressure_split", *map(str, paths)]), patch("sys.stdout", output):
            split.main()
        rows = list(csv.DictReader(io.StringIO(output.getvalue())))
        self.assertEqual([r["case"] for r in rows], ["hydro", "flow", "dynamic", "loaded", "matched"]*2)
        self.assertEqual([r["backend"] for r in rows], ["cpu-mg"]*5 + ["cuda-mg"]*5)
        self.assertEqual((rows[9]["n"], rows[9]["shift_cells"]), ("32", "-0.75"))
        self.assertAlmostEqual(float(rows[0]["linear_error_l2_n"]), 0.)
        self.assertAlmostEqual(float(rows[1]["free_power_w"]), 2e-7, places=15)
        self.assertAlmostEqual(float(rows[1]["gravity_power_w"]), -2e-7, places=15)
        self.assertAlmostEqual(float(rows[1]["defect_power_w"]), 2e-7, places=15)
        self.assertAlmostEqual(float(rows[1]["abs_defect_power_w"]), 8e-7, places=15)
        self.assertAlmostEqual(float(rows[2]["linear_error_l2_n"]), .0005)
        self.assertAlmostEqual(float(rows[3]["linear_error_l2_n"]), .0005)
        self.assertEqual(float(rows[3]["head_shift_pressure_max_pa"]), 5e-12)
        self.assertEqual(float(rows[3]["head_shift_speed_max_m_s"]), 3e-13)
        for i, summary in enumerate(rows[:5]):
            group = raw[3*i:3*i+3]
            for name in ("applied", "cell"):
                expected = math.hypot(*(r[name+"_force_n"]-r["exact_force_n"] for r in group))
                self.assertAlmostEqual(float(summary[name+"_error_l2_n"]), expected, places=14)
            self.assertAlmostEqual(float(summary["kinetic_change_j"]) + float(summary["correction_j"]),
                                   .01*float(summary["free_power_w"]), places=16)

    def test_metadata_schema_and_no_partial_publication(self):
        path = self.write(measurements())
        with self.assertRaisesRegex(ValueError, "Duplicate run"):
            split.audit([path, path])
        last = self.write(measurements(n=32)[:-1], "truncated.csv")
        output, error = io.StringIO(), io.StringIO()
        with patch("sys.argv", ["pressure_split", str(path), str(last)]), patch("sys.stdout", output), \
                patch("sys.stderr", error), self.assertRaises(SystemExit) as status:
            split.main()
        self.assertEqual(status.exception.code, 2)
        self.assertIn("complete matched z", error.getvalue())
        self.assertEqual(output.getvalue(), "")
        last.write_text("backend,n,shift_cells\n")
        with self.assertRaisesRegex(ValueError, "header"):
            split.audit([last])
        with self.assertRaisesRegex(ValueError, "trailing"):
            split.audit([self.write(measurements()*2)])

    def test_invalid_inputs_and_axis_identities(self):
        for index, changes, reason in [
            (0, dict(backend="gpu"), "Unexpected pressure backend"),
            (0, dict(n=257), "Invalid grid edge"),
            (3, dict(shift_cells=.5), "Changed backend"),
            (5, dict(axis="x"), "Expected flow axis z"),
            (6, dict(case="loaded"), "Expected dynamic axis x"),
            (6, dict(iterations=1.5), "integer for iterations"),
            (7, dict(iterations=20), "metrics differ"),
            (0, dict(divergence_s_inv=2e-7), "outside solver limits"),
            (0, dict(speed_max_m_s=-.01), "speed error"),
            (9, dict(head_shift_pressure_max_pa=math.nan), "Nonfinite head_shift"),
            (1, dict(gravity_power_w=math.inf), "Nonfinite gravity_power"),
            (0, dict(head_shift_speed_max_m_s=1e-13), "Invalid head_shift_speed"),
            (9, dict(head_shift_pressure_max_pa=2e-8), "Invalid head_shift_pressure"),
            (9, dict(head_shift_speed_max_m_s=-1.), "Invalid head_shift_speed"),
            (10, dict(head_shift_speed_max_m_s=1e-9), "metrics differ"),
            (9, dict(pressure_rms_pa=.0042), "head shift in pressure_rms"),
            (0, dict(head_gradient_pa_m=.9), "head gradient"),
            (12, dict(dynamic_gradient_pa_m=.1), "dynamic gradient"),
            (1, dict(constrained_volume_m3=.1), "constrained volume"),
            (1, dict(blocked_volume_m3=.02), "blocked volume"),
            (1, dict(free_volume_m3=.8), "free volume"),
            (1, dict(flux_volume_m3=.88), "flux volume"),
            (2, dict(gravity_force_n=-.1), "gravity force"),
            (9, dict(reaction_correction_n=.02), "reaction correction"),
            (3, dict(applied_force_n=.1), "force reaction"),
            (6, dict(cell_force_n=-.1), "cell reaction"),
            (6, dict(exact_force_n=.01), "exact force"),
            (12, dict(pressure_rms_pa=.01), "analytic pressure"),
            (3, dict(linear_force_n=.3), "linear force"),
            (10, dict(linear_force_n=.3), "linear force shift"),
            (7, dict(boundary_power_w=.2), "sealed boundary"),
            (8, dict(divergence_power_w=.01), "pressure work"),
            (3, dict(potential_flux_power_w=.01), "potential flux"),
            (5, dict(dynamic_power_w=.02), "dynamic power"),
            (4, dict(abs_defect_power_w=1e-7), "absolute defect power"),
            (6, dict(abs_defect_power_w=.02), "zero-head absolute defect"),
            (1, dict(abs_defect_power_w=.02), "Excess defect at rest"),
            (5, dict(kinetic_change_j=.1), "kinetic energy"),
            (6, dict(correction_j=-.001), "Negative energy"),
        ]:
            rows = measurements()
            rows[index].update(changes)
            with self.subTest(changes=changes), self.assertRaisesRegex(ValueError, reason):
                split.audit([self.write(rows)])

    def test_wrong_head_reaction_with_consistent_single_case_forces(self):
        rows = measurements()
        # Preserve the cell correction, end reaction and net force balance.
        rows[10]["cell_force_n"] += .002
        rows[10]["applied_force_n"] += .002
        rows[10]["free_force_n"] -= .002
        with self.assertRaisesRegex(ValueError, "head reaction shift"):
            split.audit([self.write(rows)])


if __name__ == "__main__":
    unittest.main()
