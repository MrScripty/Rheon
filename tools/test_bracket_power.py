"""Check bracket load and work partitions with exact integrals on the L shape."""

import csv
import io
import json
import math
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from bracket_alignment_inputs import WORK
import bracket_power
from bracket_startup import BUDGET, DUAL, TRACES
from compare_bracket_walls import OPEN
from test_bracket_patches import geometry


class BracketPowerTests(unittest.TestCase):
    def setUp(self):
        tempdir = TemporaryDirectory()
        self.addCleanup(tempdir.cleanup)
        self.path = Path(tempdir.name) / "open.patches.csv"
        n = 10
        pieces = list(geometry(n, (0, 0, 0)))
        rows = {
            "patches": [
                [
                    "step",
                    "time_s",
                    "dt_s",
                    "patch",
                    "cell",
                    "x_m",
                    "y_m",
                    "z_m",
                    "ax_m2",
                    "ay_m2",
                    "az_m2",
                    "pressure_pa",
                    "cell_pressure_pa",
                    "shear_x_pa",
                    "shear_y_pa",
                    "shear_z_pa",
                    "shear_dissipation_w",
                ]
            ],
            "history": [OPEN],
            "budget": [(*BUDGET, *DUAL, *TRACES, "integrated")],
            "viscous": [WORK],
        }
        previous = start = displacement = 0.0
        for step, (t, a) in enumerate(
            ((0.002, 1), (0.006, 4), (0.0105, 2), (0.012, -2)), 1
        ):
            dt = t - previous
            s = min(t / 0.006, 1.0)
            end = 0.1 * s * s * (3 - 2 * s)
            volume = 0.1 * (0.006 * (s**3 - 0.5 * s**4) + max(0, t - 0.006))
            for idx, (axis, plane, cell, centre, vector) in enumerate(pieces):
                p = 5 + a * (axis == 0 and plane < 0)
                pc = 5 + 2 * a * (cell % n == 2)
                shear = a * (axis == 1 and plane == 0.42)
                power = a**2 * abs(vector[axis])
                rows["patches"].append(
                    [
                        step,
                        t,
                        dt,
                        idx,
                        cell,
                        *centre,
                        *vector,
                        p,
                        pc,
                        shear,
                        0,
                        0,
                        power,
                    ]
                )
            pressure = a * 0.58 * 0.44
            shear = a * 0.37 * 0.44
            inlet = volume - displacement
            rows["history"].append([step, t, dt, pressure, shear, inlet, inlet, 0, 0])
            prescribed = (end - start) / (2 * n)
            transport = (pressure + shear) * dt - prescribed
            # A nonzero blocked transfer distinguishes the staggered
            # momentum result from the recorded surface and through-flow.
            budget = dict(
                step=step,
                time_s=t,
                dt_s=dt,
                target_m_s=0.1,
                ramp_s=0.006,
                integrated=1,
                inlet_start_m_s=start,
                inlet_end_m_s=end,
                pressure_x_n=pressure,
                viscous_x_n=shear,
                prescribed_change_x_ns=prescribed,
                solid_pressure_x_ns=pressure * dt,
                solid_viscosity_x_ns=shear * dt,
                transport_x_ns=transport,
                dual_exterior_x_ns=transport + a * dt,
                dual_blocked_x_ns=-a * dt,
            )
            rows["budget"].append([budget.get(k, 0) for k in rows["budget"][0]])
            work = dict(
                step=step,
                time_s=t,
                dt_s=dt,
                edge=n,
                kinetic_before_j=10,
                kinetic_after_j=10 - dt * a**2,
                dissipation_w=2 * a**2,
            )
            rows["viscous"].append([work.get(k, 0) for k in WORK])
            previous, start, displacement = t, end, volume
        for key, data in rows.items():
            with self.file(key).open("w", newline="") as stream:
                csv.writer(stream).writerows(data)

    def file(self, key):
        return self.path.with_name(f"open.{key}.csv")

    def summary(self):
        return bracket_power.summarize(self.path)

    def mutation(self, key, message, change):
        path = self.file(key)
        original = path.read_text()
        rows = list(csv.reader(io.StringIO(original)))
        change(rows)
        try:
            with path.open("w", newline="") as stream:
                csv.writer(stream).writerows(rows)
            with self.assertRaisesRegex(ValueError, message):
                self.summary()
        finally:
            path.write_text(original)

    def bad_field(self, key, message, row, column, value):
        def change(rows):
            index = rows[0].index(column) if isinstance(column, str) else column
            rows[row][index] = value

        self.mutation(key, message, change)

    def test_signed_reaction_and_time_weighted_power(self):
        result = self.summary()
        self.assertEqual((result["edge"], result["method"]), (10, "full-cell"))
        self.assertEqual(len(result["rows"]), 4)
        for phase, mean, square in (("ramp", 3, 11), ("hold", 1, 4)):
            row = result[phase]
            self.assertAlmostEqual(row["dt_s"], 0.006)
            self.assertAlmostEqual(row["area_m2"], 1.4198)
            self.assertAlmostEqual(row["pressure_n"], 0.2552 * mean)
            self.assertAlmostEqual(row["cell_pressure_n"], 2 * 0.2552 * mean)
            self.assertAlmostEqual(row["shear_n"], 0.1628 * mean)
            self.assertAlmostEqual(row["drag_n"], 0.418 * mean)
            self.assertAlmostEqual(row["momentum_n"], 1.418 * mean)
            self.assertAlmostEqual(row["patch_w"], 1.4198 * square)
            self.assertAlmostEqual(row["total_w"], 2 * square)
        self.assertAlmostEqual(result["rows"][-1]["momentum_n"], -2 * 1.418)

    def test_exact_partitions_and_reentrant_cap_area(self):
        result = self.summary()
        for row in [*result["rows"], result["ramp"], result["hold"]]:
            for key in (
                "pressure_n",
                "shear_n",
                "drag_n",
                "cell_pressure_n",
                "patch_w",
                "area_m2",
            ):
                for grouping in ("by_face", "by_region"):
                    self.assertAlmostEqual(
                        math.fsum(part[key] for part in row[grouping].values()),
                        row[key],
                    )
                for name, parts in row["by_face_region"].items():
                    self.assertAlmostEqual(
                        math.fsum(part[key] for part in parts.values()),
                        row["by_face"][name][key],
                    )
        ramp = result["ramp"]
        w = 1 / 32
        notch = ramp["by_region"]["reentrant_edge"]
        self.assertAlmostEqual(notch["area_m2"], 2 * w * 0.44 + 6 * w**2)
        self.assertAlmostEqual(notch["shear_n"], 3 * w * 0.44)
        self.assertAlmostEqual(
            ramp["by_face_region"]["−Z 0.28"]["reentrant_edge"]["patch_w"],
            11 * 3 * w**2,
        )

    def test_bad_patch_fields(self):
        for field, value, reason in (
            (0, 2, "sequence"),
            (1, 0.001, "clock"),
            (3, 1, "indices"),
            (4, 2.5, "Non-integer"),
            (8, -0.001, "area"),
            (11, 0, "pressure force disagrees"),
            (13, 1, "Non-tangential"),
            (16, -1, "dissipation"),
            (16, 3, "dissipation"),
            (16, "nan", "Invalid patch data"),
        ):
            with self.subTest(field=field, value=value):
                self.bad_field("patches", reason, 1, field, value)

    def test_strip_count_is_distinct_from_patch_power(self):
        expected = self.summary()
        with self.assertRaisesRegex(ValueError, "header"):
            bracket_power.strip_regions(self.path, 10, 4, expected["rows"])
        data = list(csv.reader(io.StringIO(self.path.read_text())))
        data[0][-1] = "wall_strips"
        for row in data[1:]:
            row[-1] = 4
        with self.path.open("w", newline="") as stream:
            csv.writer(stream).writerows(data)
        with self.assertRaisesRegex(ValueError, "header"):
            self.summary()
        with self.assertRaisesRegex(ValueError, "strip count"):
            bracket_power.strip_regions(self.path, 10, 3, expected["rows"])
        actual = bracket_power.strip_regions(self.path, 10, 4, expected["rows"])
        for w in ("ramp", "hold"):
            for label, group in actual[w]["by_region"].items():
                self.assertNotIn("patch_w", group)
                for key in ("pressure_n", "shear_n", "drag_n", "area_m2"):
                    self.assertAlmostEqual(
                        group[key], expected[w]["by_region"][label][key]
                    )

    def test_partial_or_changing_geometry(self):
        self.mutation("patches", "header", lambda rows: rows[0].pop())
        self.mutation("patches", "geometry changed", lambda rows: rows.pop())
        self.bad_field("patches", "geometry changed", -1, "x_m", 0.3)
        self.bad_field("patches", "cell pressures", 1, "cell_pressure_pa", 1)
        self.bad_field("patches", "viscous force", -1, "shear_x_pa", 1)

    def test_bad_viscous_and_momentum_records(self):
        def shift(rows):
            for row in rows[1:]:
                row[4] = 0.5

        self.mutation("viscous", "matching clocks", lambda rows: rows.pop())
        self.mutation("viscous", "unshifted", shift)
        self.bad_field("budget", "integrated flag", -1, "integrated", 0)
        self.bad_field("budget", "closure_x_ns", 1, "dual_exterior_x_ns", 0)
        self.bad_field("history", "net outlet", 1, "outlet_backflow_m3", 1e-5)

    def test_cli_outputs_complete_json(self):
        with (
            patch("sys.argv", ["bracket_power.py", str(self.path)]),
            patch("sys.stdout", new_callable=io.StringIO) as stdout,
        ):
            bracket_power.main()
        self.assertEqual(json.loads(stdout.getvalue()), self.summary())
