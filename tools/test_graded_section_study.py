"""Verify matched wake cases and physical slab comparisons without running CFD."""

import csv
from contextlib import redirect_stdout
from io import StringIO
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import graded_section_study as study
from test_backstep_gaps import REFERENCE, STRAIGHT
from test_backstep_wake import example


class Inputs(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name) / "study"

    def test_matched_flux_redistributes_the_ledge_and_roof(self):
        runs = list(study.cases())
        self.assertEqual(len(runs), 16)
        self.assertEqual(
            {r.folder(self.root).relative_to(self.root).as_posix() for r in runs},
            {
                f"plane/{mode}/{inlet}_x4_y{below}"
                for mode in ("limited", "donor")
                for inlet in ("linear", "both", "roof", "transfer")
                for below in (8, 20)
            },
        )
        for below in (8, 20):
            grid = {
                r.tag.split("_")[0]: study.layers(r, REFERENCE)
                for r in runs
                if r.below == below and r.mode == "donor"
            }
            rates = {}
            for name, plan in grid.items():
                self.assertEqual(len(plan), below + 64)
                self.assertEqual(plan[below][1], 1)
                rates[name] = sum((hi - lo) * u for _, lo, hi, u, *_ in plan)
            self.assertAlmostEqual(rates["linear"], STRAIGHT)
            self.assertAlmostEqual(rates["roof"] - STRAIGHT, 0.7 * 0.8 * 0.9 / 2)
            self.assertAlmostEqual(rates["both"] - rates["roof"], 0.7 * 0.1 * 0.75 / 2)
            self.assertAlmostEqual(rates["transfer"], rates["roof"])
            self.assertGreater(grid["transfer"][below][3], grid["roof"][below][3])
            self.assertLess(grid["transfer"][-1][3], grid["roof"][-1][3])

    def test_shared_input_and_clock_are_passed_to_the_solver(self):
        study.prepare(self.root, REFERENCE)
        self.assertEqual(len(list((self.root / "inlet").glob("*.csv"))), 8)
        clock = self.root / "clock.csv"
        study.check_clock(clock, accepted=False)
        self.assertEqual(clock.read_text().splitlines()[-1], "6480,120.0,0.015625")
        with patch.object(study.subprocess, "run") as launch:
            for run in study.cases():
                study.run_case(self.root, Path("/solver"), run)
                args, kwargs = launch.call_args
                self.assertEqual(
                    args[0],
                    [
                        Path("/solver"),
                        self.root / "inlet" / (run.tag + ".csv"),
                        run.folder(self.root),
                        "4",
                        "14",
                        "0.03125",
                        "120",
                        "1",
                        "1",
                        run.mode,
                        "--balance",
                        "--stations",
                        "--clock",
                        clock,
                    ],
                )
                self.assertTrue(kwargs["check"])
        with self.assertRaises(FileExistsError):
            study.prepare(self.root, REFERENCE)

    def test_check_both_schedule_and_accepted_steps(self):
        small = [(1, 0.25, 0.25), (2, 0.5, 0.25)]
        with patch.object(study, "schedule", return_value=small):
            for accepted in (False, True):
                path = self.root.parent / ("budgets.csv" if accepted else "clock.csv")
                header = study.balance.BUDGETS if accepted else "step,time,dt"
                rows = [(*item, 1, *[0] * 9) for item in small] if accepted else small
                study.write(path, header.split(","), rows)
                study.check_clock(path, accepted=accepted)
                variants = [
                    (rows[:-1], "Changed clock"),
                    ([rows[0], (2, 0.5, 0.1, *rows[1][3:])], "Changed clock"),
                    (rows + [rows[-1]], "Extra clock"),
                ]
                if accepted:
                    variants.append(([(1, 0.25, 0.25, 2, *[0] * 9), rows[1]], "Retry"))
                for bad, message in variants:
                    path.unlink()
                    study.write(path, header.split(","), bad)
                    with self.assertRaisesRegex(ValueError, message):
                        study.check_clock(path, accepted=accepted)

    def test_reject_swapped_inlet_even_if_both_copies_agree(self):
        study.prepare(self.root, REFERENCE)
        run = next(study.cases())
        folder = run.folder(self.root)
        folder.mkdir()
        meta = folder / "metadata.csv"
        study.write(
            meta, study.graded.META.split(","), [(4, 14, 0.03125, 120, 1, 1, 72, 8)]
        )
        source = study.inlet_file(self.root, run)
        archive = folder / "inlet.csv"
        archive.write_bytes(source.read_bytes())
        with patch.object(study, "check_clock"):
            self.assertAlmostEqual(
                study.check_inputs(self.root, run, REFERENCE), STRAIGHT
            )
        archive.write_bytes((source.parent / "roof_x4_y8.csv").read_bytes())
        with self.assertRaisesRegex(ValueError, "differs"):
            study.check_inputs(self.root, run, REFERENCE)
        source.write_bytes(archive.read_bytes())
        with self.assertRaisesRegex(ValueError, "planned inlet"):
            study.check_inputs(self.root, run, REFERENCE)
        meta.write_text(meta.read_text().replace(",120,", ",119,"))
        with self.assertRaisesRegex(ValueError, "duration"):
            study.check_inputs(self.root, run, REFERENCE)

    def test_reject_unplanned_method_disturbance_or_mislabelled_case(self):
        run = next(study.cases())
        good = dict(case=run.tag, mode=run.mode, disturbance_m_s=0.0, scalar_x="donor")
        with (
            patch.object(study.backstep_wake, "load", return_value=example()),
            patch.object(study, "check_inputs", return_value=STRAIGHT),
            patch.object(study.sections, "summarize", return_value=[good]) as rows,
        ):
            self.assertEqual(
                study.score(self.root, Path("ref"), run)[0]["rate_m3_s"], STRAIGHT
            )
            for key, value in (
                ("mode", "limited"),
                ("disturbance_m_s", 0.01),
                ("scalar_x", "limited"),
                ("case", "roof_x4_y8"),
            ):
                rows.return_value = [good, good | {key: value}]
                with self.assertRaisesRegex(ValueError, "Unexpected case"):
                    study.score(self.root, Path("ref"), run)


class Slabs(unittest.TestCase):
    def setUp(self):
        self.measured = study.backstep_sections.sections(example())
        self.rows = []
        for run in study.cases():
            for end in (40, 80, 120):
                for a, b in study.backstep_sections.REACHES:
                    for j in range(1, run.below + 1):
                        y = j / run.below
                        depth = y - 0.1
                        terms = {"slab_" + key: depth for key in study.sections.SLAB}
                        terms.update(slab_storage_pa=6 * depth, slab_residual_pa=0.0)
                        self.rows.append(
                            dict(
                                case=run.tag,
                                mode=run.mode,
                                height=run.below,
                                inlet=run.tag.split("_")[0],
                                rate_m3_s=STRAIGHT,
                                start_s=end - 40,
                                end_s=end,
                                steps=1,
                                x0=a,
                                x1=b,
                                y=y,
                                inlet_sha256=run.tag,
                                clock_sha256="shared",
                                station_shear_change_pa=y * y,
                                delta_v_m_s=depth,
                                delta_v_from_u_m_s=-depth,
                                delta_top_v_m_s=-2 * depth,
                                axial_slab_pa=3 * depth,
                                floor_pressure_pa=-0.05 * y,
                                run_flux_checks=2,
                                run_max_flux_error_m_s=0.0,
                                max_abs_residual_ns=0.0,
                                **terms,
                            )
                        )

    def test_subtract_integrated_terms_and_keep_surface_shear(self):
        slabs = list(study.slab_rows(self.rows, self.measured))
        self.assertEqual(len(slabs), 16 * 3 * 4 * 2)
        for row in slabs:
            low, high = row["y0"], row["y1"]
            depth = high - low
            self.assertIn((low, high), ((0.1, 0.5), (0.5, 1.0)))
            self.assertAlmostEqual(row["axial_slab_pa"], 3 * depth)
            self.assertAlmostEqual(row["slab_pressure_normal_pa"], 2 * depth)
            self.assertAlmostEqual(row["floor_pressure_slab_pa"], -0.05 * depth)
            self.assertAlmostEqual(row["delta_v_m_s"], depth)
            self.assertAlmostEqual(row["station_shear_change_pa"], high**2)
            self.assertAlmostEqual(row["observed_delta_v_m_s"], -(high**2 - low**2) / 2)
            mid = (row["x0"] + row["x1"]) / 2
            self.assertAlmostEqual(
                row["observed_slab_top_advection_pa"], mid * (high**3 - low**3) / 2
            )
            self.assertAlmostEqual(
                row["observed_slab_top_modeled_pa"], mid * depth / 100
            )
            self.assertAlmostEqual(
                row["observed_pressure_normal_proxy_pa"], -0.01 * depth
            )
            self.assertIsNone(row["cfl3d_axial_slab_pa"])

    def test_slab_requires_independent_closure_after_subtraction(self):
        self.rows[-1]["slab_top_modeled_pa"] += 0.01
        with self.assertRaisesRegex(ValueError, "Slab imbalance"):
            list(study.slab_rows(self.rows, self.measured))

    def test_missing_or_duplicate_rows(self):
        for inputs, measures in (
            (self.rows[:-1], self.measured),
            (self.rows[:-1] + self.rows[:1], self.measured),
            (self.rows, []),
            (self.rows, self.measured * 2),
        ):
            with self.assertRaisesRegex(ValueError, "Duplicate|Missing"):
                list(study.slab_rows(inputs, measures))

    def test_publication_requires_matched_clocks_and_a_new_directory(self):
        with tempfile.TemporaryDirectory() as folder, redirect_stdout(StringIO()):
            output = Path(folder) / "report"
            groups = [
                [r for r in self.rows if (r["case"], r["mode"]) == (run.tag, run.mode)]
                for run in study.cases()
            ]
            self.rows[-1]["clock_sha256"] = "other"
            with self.assertRaisesRegex(ValueError, "clocks differ"):
                study.publish(output, groups, self.measured)
            self.assertFalse(output.exists())
            self.rows[-1]["clock_sha256"] = "shared"
            study.publish(output, groups, self.measured)
            for name, expected in (
                ("sections", 2688),
                ("measured", 220),
                ("slabs", 384),
            ):
                with (output / (name + ".csv")).open(newline="") as stream:
                    self.assertEqual(len(list(csv.DictReader(stream))), expected)
            with self.assertRaises(FileExistsError):
                study.publish(output, groups, self.measured)


if __name__ == "__main__":
    unittest.main()
