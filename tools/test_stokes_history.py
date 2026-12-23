"""Build independent interval budgets and invalidate one claim at a time."""

import csv
import io
import math
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import stokes_history as stokes


def history(method="mac", n=48, shift=-0.25, steps=4, backend="cpu-mg"):
    """A velocity sampled at the cycle endpoints with 1% viscous decay."""
    dt = 0.008 / steps
    before = 0.0
    rows = []
    for i in range(1, steps + 1):
        a = 0 if 2 * i % steps == 0 else math.sin(2 * math.pi * i / steps)
        after = 2.5e-6 * a**2 + 3e-11
        viscous = before * 0.99**2
        pressure = (i - 2) * 1e-13 if method == "mac" else 2e-22
        loss = 2.5e-6 * (4 / steps) ** 2
        rows.append(
            dict(
                backend=backend,
                n=n,
                shift_cells=shift,
                steps=steps,
                method=method,
                step=i,
                iterations=40 + i,
                time_s=i * dt,
                amplitude=a,
                speed_rms_m_s=i * 1e-6,
                speed_max_m_s=i * 7e-6,
                unit_rms_m_s=0.001,
                pressure_rms_pa=i * 2e-5,
                pressure_max_pa=i * 9e-5,
                shear_rms_pa=i * 1.5e-6,
                shear_max_pa=i * 5e-6,
                unit_shear_rms_pa=2.5e-5,
                unit_shear_max_pa=9e-5,
                shear_force_error_n=(i - 1) * 1e-7,
                pressure_force_error_n=i * 2e-4,
                quadratic_force_error_n=i * 4e-6,
                normal_reaction_n=(i - 1) * 2e-9,
                divergence_s_inv=i * 1e-12,
                bound_s_inv=0.125 / dt,
                before_j=before,
                viscous_j=viscous,
                dissipation_w=before * 0.02 / dt,
                explicit_j=before * 0.01**2,
                body_j=after + loss - viscous - pressure,
                pressure_j=pressure,
                flux_j=2e-22,
                projection_loss_j=loss,
                after_j=after,
                energy_error_j=0.0,
                impulse_error_ns=i * 1e-19,
            )
        )
        before = after
    return rows


def material_history(method="donor", backend="cpu-mg"):
    rows = history(method=method, backend=backend)
    for r in rows:
        for name in (
            "normal_reaction_n",
            "pressure_j",
            "flux_j",
            "projection_loss_j",
            "after_j",
            "energy_error_j",
            "impulse_error_ns",
        ):
            del r[name]
        # Transport changes the energy sampled before the viscous stage.
        for name in ("before_j", "viscous_j", "explicit_j", "dissipation_w"):
            r[name] *= 0.75
        if method.removesuffix("-outer") == "planar":
            r["bound_s_inv"] *= 1.2
        if method.removesuffix("-outer") == "average":
            r["bound_s_inv"] *= 1.5
        if backend == "cuda-mg":
            r["bound_s_inv"] = math.nextafter(r["bound_s_inv"], math.inf)
        if method.endswith("-outer"):
            r["bound_s_inv"] = math.nextafter(3 * r["bound_s_inv"], math.inf)
    rows[-1]["body_j"] = -1e-6
    return rows


class HistoryTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.folder = Path(tmp.name)

    def write(self, rows, name="cycle.csv", *, material=False):
        path = self.folder / name
        with path.open("w", newline="") as stream:
            fields = material_history()[0] if material else history()[0]
            writer = csv.DictWriter(stream, fields.keys())
            writer.writeheader()
            writer.writerows(rows)
        return path

    def reject(self, rows, cause):
        path = self.write(rows)
        with self.assertRaises(ValueError) as error:
            stokes.audit([path])
        self.assertEqual(str(error.exception).split(" — ", 1)[-1], cause)

    def test_material_summary_keeps_signed_work_and_advection(self):
        rows = (
            material_history()
            + material_history("centered")
            + material_history("planar")
        )
        path = self.write(rows, material=True)
        gpu = self.write(material_history(backend="cuda-mg"), "gpu.csv", material=True)
        parsed = stokes.audit([path, gpu], material=True)
        self.assertEqual(parsed[:12], rows)
        summaries = stokes.summaries(parsed)
        self.assertEqual(
            [r["method"] for r in summaries], ["donor", "centered", "planar", "donor"]
        )
        self.assertAlmostEqual(
            summaries[0]["dissipation_j"], 0.75 * (5e-6 + 9e-11) * 0.02, delta=1e-20
        )
        self.assertAlmostEqual(
            summaries[0]["body_j"], sum(r["body_j"] for r in rows[:4]), delta=1e-20
        )
        for name in (
            "normal_reaction_n",
            "after_j",
            "work_mismatch_j",
            "impulse_error_ns",
        ):
            self.assertNotIn(name, summaries[0])
        with (
            patch("sys.argv", ["stokes_history", "--material", str(path), str(gpu)]),
            patch("sys.stdout", io.StringIO()) as out,
        ):
            stokes.main()
        printed = list(csv.DictReader(io.StringIO(out.getvalue())))
        self.assertEqual(tuple(printed[0]), stokes.MATERIAL_SUMMARY)
        self.assertEqual(
            printed, [{k: str(v) for k, v in r.items()} for r in summaries]
        )

    def test_two_sample_walls_share_the_underlying_strain_bound(self):
        rows = [row for method in stokes.TRANSPORT for row in material_history(method)]
        path = self.write(rows, material=True)
        result = stokes.summaries(stokes.audit([path], material=True))
        self.assertEqual([r["method"] for r in result], list(stokes.TRANSPORT))
        size = len(stokes.MATERIAL_METHODS)
        for before, after in zip(result[:size], result[size:], strict=True):
            self.assertAlmostEqual(after["bound_s_inv"], 3 * before["bound_s_inv"])
        for row in rows:
            if row["method"] == "planar-outer":
                row["bound_s_inv"] /= 3
        with self.assertRaisesRegex(ValueError, "Changed strain bound"):
            stokes.audit([self.write(rows, material=True)], material=True)

    def test_material_and_stokes_require_their_own_schema_and_methods(self):
        cases = [
            (self.write(history()), True, "Invalid material history header"),
            (
                self.write(material_history(), "m.csv", material=True),
                False,
                "Invalid Stokes history header",
            ),
            (self.write(history("donor"), "bad_s.csv"), False, "Unknown Stokes method"),
            (
                self.write(material_history("mac"), "bad_m.csv", material=True),
                True,
                "Unknown material method",
            ),
        ]
        for path, material, message in cases:
            with self.assertRaisesRegex(ValueError, message + "$"):
                stokes.audit([path], material=material)

    def test_material_invalid_viscosity_and_incomplete_cycles(self):
        for step, name, value, cause in [
            (1, "before_j", 1e-7, "The first interval must start from rest"),
            (2, "viscous_j", 1.0, "Inconsistent viscous energy"),
            (3, "bound_s_inv", 600.0, "Invalid viscous stability number"),
            (4, "amplitude", 0.12, "Wrong endpoint sine amplitude"),
            (4, "body_j", "inf", "Nonfinite body_j"),
            (
                4,
                "pressure_force_error_n",
                -0.5,
                "Negative error, reaction or solver metric",
            ),
        ]:
            rows = material_history()
            rows[step - 1][name] = value
            with self.assertRaisesRegex(ValueError, cause + "$"):
                stokes.audit([self.write(rows, material=True)], material=True)
        rows = material_history("planar")
        with self.assertRaisesRegex(
            ValueError, "Incomplete material history for planar$"
        ):
            stokes.audit([self.write(rows[:-1], material=True)], material=True)
        f = self.write(rows, material=True)
        with self.assertRaisesRegex(
            ValueError, "Duplicate material history for planar$"
        ):
            stokes.audit([f, f], material=True)

    def test_temporal_statistics_match_independent_budgets(self):
        rows = history()
        original = self.write(rows)
        parsed = stokes.audit([original])
        self.assertEqual(parsed, rows)
        for key in ("n", "steps", "step", "iterations"):
            self.assertIsInstance(parsed[0][key], int)
        (summary,) = stokes.summaries(parsed)
        self.assertEqual(summary["iterations"], 170)
        rms_scale = math.sqrt(30 / 4)
        expected = dict(
            dt_s=0.002,
            speed_rms_m_s=1e-6 * rms_scale,
            speed_max_m_s=28e-6,
            pressure_rms_pa=2e-5 * rms_scale,
            pressure_max_pa=36e-5,
            shear_rms_pa=1.5e-6 * rms_scale,
            shear_max_pa=2e-5,
            shear_force_error_n=math.sqrt(14 / 4) * 1e-7,
            pressure_force_error_n=2e-4 * rms_scale,
            quadratic_force_error_n=4e-6 * rms_scale,
            normal_reaction_n=math.sqrt(14 / 4) * 2e-9,
            impulse_error_ns=4e-19,
            work_mismatch_j=2e-13 - 2e-22,
            stability_number=0.125,
            after_j=3e-11,
            pressure_j=2e-13,
            dissipation_j=(5e-6 + 9e-11) * 0.02,
            projection_loss_j=1e-5,
        )
        for key, value in expected.items():
            self.assertAlmostEqual(
                summary[key], value, delta=abs(value) * 1e-13, msg=key
            )
        with (
            patch("sys.argv", ["stokes_history", str(original)]),
            patch("sys.stdout", io.StringIO()) as out,
        ):
            stokes.main()
        (printed,) = csv.DictReader(io.StringIO(out.getvalue()))
        self.assertEqual(tuple(printed), stokes.SUMMARY)
        self.assertEqual(printed, {k: str(v) for k, v in summary.items()})

    def test_disjoint_subsets_interleaving_and_odd_cycle(self):
        paths = [
            self.write(
                [
                    row
                    for pair in zip(history(), history("split6"), strict=True)
                    for row in pair
                ]
            ),
            self.write(history("diagonal6"), "weights.csv"),
            self.write(history("split6", 164, 0.5, 5, "cuda-mg"), "other.csv"),
        ]
        rows = stokes.audit(paths)
        self.assertEqual(len(rows), 17)
        self.assertEqual(
            [s["method"] for s in stokes.summaries(rows)],
            ["mac", "split6", "diagonal6", "split6"],
        )
        with self.assertRaisesRegex(ValueError, "Duplicate Stokes history for split6$"):
            stokes.audit(paths + [paths[-1]])
        with self.assertRaisesRegex(
            ValueError, "^Expected at least one Stokes history$"
        ):
            stokes.audit([])

    def test_schema_errors_and_no_partial_output(self):
        self.reject([], "Empty Stokes history")
        a = self.write(history())
        b = self.write(history(), "bad.csv")
        b.write_text(b.read_text().replace("body_j", "body_w"))
        with (
            patch("sys.argv", ["stokes_history", str(a), str(b)]),
            patch("sys.stdout", io.StringIO()) as out,
            patch("sys.stderr", io.StringIO()) as err,
            self.assertRaises(SystemExit) as error,
        ):
            stokes.main()
        self.assertEqual(error.exception.code, 2)
        self.assertIn(f"{b} line 1 — Invalid Stokes history header", err.getvalue())
        self.assertEqual(out.getvalue(), "")
        b.write_text(a.read_text().splitlines()[0] + "\ncpu-mg,48\n")
        with self.assertRaisesRegex(
            ValueError, "line 2 — Expected a complete Stokes interval$"
        ):
            stokes.audit([b])

    def test_missing_repeated_changed_and_misordered_controls(self):
        rows = history("diagonal6")
        self.reject(history() + rows[:-1], "Incomplete Stokes history for diagonal6")
        for bad in ([*rows, rows[0]], rows[1:], [rows[1], rows[0], *rows[2:]]):
            self.reject(bad, "Missing, repeated or out-of-order interval")
        for key, value in [
            ("n", 50),
            ("steps", 5),
            ("shift_cells", 0.25),
            ("backend", "cuda-mg"),
        ]:
            self.reject(
                history() + [dict(rows[0], **{key: value})],
                "Changed backend, grid, shift or step count",
            )
        split = history("split6")
        split[0]["bound_s_inv"] *= 1.01
        self.reject(rows + split, "Changed strain bound for the same inertia")
        split[0]["unit_rms_m_s"] *= 0.95
        self.reject(
            rows + split, "Changed unit velocity or wall stress on the same grid"
        )

    def test_invalid_fields_and_limits(self):
        cases = [
            ("backend", "cuda", "Unknown pressure backend"),
            ("method", "other", "Unknown Stokes method"),
            ("n", 31, "Invalid grid edge or X shift"),
            ("shift_cells", -0.51, "Invalid grid edge or X shift"),
            ("steps", 4097, "Invalid interval or step count"),
            ("step", 0, "Invalid interval or step count"),
            ("iterations", "41.0", "Expected an integer for iterations"),
            ("iterations", 2001, "Invalid iteration count"),
            ("time_s", 0.001, "Interval time does not match the prescribed cycle"),
            ("amplitude", 0.99, "Wrong endpoint sine amplitude"),
            ("speed_rms_m_s", 1e-3, "speed_rms_m_s exceeds its peak"),
            ("pressure_max_pa", 0.0, "pressure_rms_pa exceeds its peak"),
            ("shear_rms_pa", 5.1e-6, "shear_rms_pa exceeds its peak"),
            ("unit_rms_m_s", 0.0, "Expected positive unit amplitudes"),
            ("unit_shear_max_pa", 1e-8, "unit_shear_rms_pa exceeds its peak"),
            ("normal_reaction_n", 1.0, "The first interval must start from rest"),
            (
                "pressure_force_error_n",
                -0.1,
                "Negative error, reaction or solver metric",
            ),
            ("divergence_s_inv", 1.1e-7, "Excessive projected divergence"),
            ("bound_s_inv", 501.0, "Invalid viscous stability number"),
            ("impulse_error_ns", 1e-9, "Excessive impulse defect"),
            ("after_j", " 0", "Malformed after_j"),
        ]
        for key in ("shift_cells", *list(history()[0])[7:]):
            cases.append((key, "nan", f"Nonfinite {key}"))
        for key, value, cause in cases:
            with self.subTest(key=key, value=value):
                rows = history()
                rows[0][key] = value
                self.reject(rows, cause)

    def test_stage_energy_and_impulse_work(self):
        for key, value, message in [
            ("before_j", 7e-6, "Kinetic energy discontinuity"),
            ("projection_loss_j", -1e-9, "Negative kinetic energy or loss"),
            ("explicit_j", 1e-7, "Explicit correction exceeds the strain bound"),
            ("explicit_j", 0.0, "Dissipation exceeds the velocity-increment bound"),
            ("viscous_j", 1e-6, "Inconsistent viscous energy"),
            ("body_j", 1e-6, "Inconsistent body and projection energy"),
            ("energy_error_j", 1e-16, "Inconsistent interval energy defect"),
            ("flux_j", 1e-6, "Pressure flux work exceeds the divergence bound"),
        ]:
            rows = history()
            rows[1][key] = value
            self.reject(rows, message)
        # Keep the kinetic update unchanged while moving work from body to pressure.
        for method, amount, message in [
            ("mac", 1e-4, "Pressure work exceeds the projection increment bound"),
            ("diagonal6", 1e-12, "Weighted pressure and flux work differ"),
            ("split6", -1e-12, "Weighted pressure and flux work differ"),
        ]:
            rows = history(method)
            rows[1]["pressure_j"] += amount
            rows[1]["body_j"] -= amount
            self.reject(rows, message)


if __name__ == "__main__":
    unittest.main()
