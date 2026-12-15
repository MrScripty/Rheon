"""Analytic graded growth histories with independent velocity and stress traces."""

from contextlib import redirect_stderr, redirect_stdout
import csv
import io
from itertools import pairwise
import math
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import backstep_growth as growth
import graded_growth_compare as solver
import test_graded_transport_compare as transport
from test_graded_backstep_compare import write

FACES = (0, 0.0625, 0.5, 1, 1.0625, 1.25, 3, 4, 6, 8.75, 9)
NY = len(FACES) - 1
LIP = 3


def reference():
    return {
        x: tuple(
            SimpleNamespace(
                y=y, u=(x + 1) * y + x, v=3 * y - 2 * x, uv=-0.003 * (y + x - 1.5)
            )
            for y in (growth.UPPER if x == 0 else growth.HEIGHTS)
        )
        for x in growth.STATIONS
    }


def history(
    path, mode="limited", *, planes=1, changed=False, modulation=0.0, disturbance=0.0
):
    with patch.object(transport, "EDGES", FACES):
        transport.fixture(
            path, mode, samples=2, change_dt=changed, amplitude=disturbance
        )
    write(
        path / "metadata.csv", solver.graded.META, [(2, 14, 0.5, 2, planes, 1, NY, LIP)]
    )
    write(path / "scalar_transport.csv", "x,y,z", [("limited", "donor", "donor")])
    factors = [1 + modulation * math.cos(math.tau * k / planes) for k in range(planes)]
    log = path / "transport.csv"
    with log.open(newline="") as stream:
        header, *rows = csv.reader(stream)
    if planes == 1:
        for row in rows:
            row[-4:] = [0] * 4
    if modulation:
        # The U trace occupies one half of the 2H region sampled at t=0.
        initial = math.sqrt(sum((v - 1) ** 2 for v in factors) / (2 * planes))
        rows[0][-4] = initial
        rows[0][-1] = math.hypot(initial, 0.5 * disturbance)
    write(log, ",".join(header), rows)
    if modulation:
        write(
            path / "inlet_mode.csv",
            "amplitude,k,factor",
            [(modulation, k, v) for k, v in enumerate(factors)],
        )
    else:
        (path / "inlet_mode.csv").unlink(missing_ok=True)
    momentum = 8 * sum(v * v for v in factors) / planes
    thickness = 8 * sum(v * (1 - v) for v in factors) / planes
    write(
        path / "inlet_flux.csv",
        solver.FLUX,
        [(8, 8, 8, momentum, 8e-6, 80, 0.0, thickness)],
    )

    profiles = []
    edges = []
    legacy = []
    for time, sign in ((1, 1), (2, -1)):
        for x in (*growth.STATIONS, 10):
            start = LIP if x == 0 else 0
            for j, (lo, hi) in enumerate(pairwise(FACES[start:]), start):
                y = (lo + hi) / 2
                step = 3 * time
                if x != 10:
                    profiles.append(
                        (
                            step,
                            time,
                            x,
                            j,
                            y,
                            (x + 1) * y + x + sign,
                            3 * y - 2 * x - 2 * sign,
                        )
                    )
                if j == start:
                    continue
                du = lo + x + sign
                dv = -1.5
                molecular = (du + dv) / 36000
                # Multi-plane stress differs from the product of the means.
                modeled = 0.003 * (du + dv) + (0.002 if planes > 1 else 0)
                centered = lo + x + sign
                row = (
                    step,
                    time,
                    x,
                    j,
                    lo,
                    du,
                    dv,
                    0.003,
                    molecular,
                    modeled,
                    molecular + modeled,
                    centered - lo / 10,
                    centered,
                )
                if x != 10:
                    edges.append(row)
                if x in (1, 4, 6, 10):
                    legacy.append(row)
    write(path / "growth_profiles.csv", solver.graded.PROFILES, profiles)
    if planes > 1:
        write(
            path / "growth_span.csv",
            "step,time,x,j,y,k,u,v",
            ((*row[:5], k, *row[5:]) for row in profiles for k in range(planes)),
        )
    else:
        (path / "growth_span.csv").unlink(missing_ok=True)
    write(path / "growth_shear.csv", solver.shear.SHEAR, edges)
    write(path / "shear.csv", solver.shear.SHEAR, legacy)


class GrowthTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.run = Path(temp.name) / "probe"
        history(self.run)
        self.ref = reference()

    def check(self, window=2):
        return solver.compare(self.run, self.ref, window)

    def modify(self, table, index, field, value):
        path = self.run / (table + ".csv")
        with path.open(newline="") as stream:
            header, *rows = csv.reader(stream)
        rows[index][header.index(field)] = value
        write(path, ",".join(header), rows)

    def test_velocity_means_applied_flux_and_stress_at_measured_heights(self):
        summaries, points = self.check()
        self.assertEqual(len(summaries), 10)
        self.assertEqual(len(points), 179)
        for r in points:
            x, y = r["x"], r["y"]
            u, v = (x + 1) * y + x, 3 * y - 2 * x
            modeled = 0.003 * (y + x - 1.5)
            self.assertAlmostEqual(r["u"], u)
            self.assertAlmostEqual(r["v"], v)
            self.assertAlmostEqual(r["modeled_pa"], modeled)
            self.assertAlmostEqual(r["measured_uv"], -modeled)
            self.assertAlmostEqual(r["modeled_uv"], -modeled)
            self.assertAlmostEqual(r["nu_eff_m2_s"], 0.003 + 1 / 36000)
            self.assertAlmostEqual(r["du_dy_s"], x + y)
            self.assertAlmostEqual(r["dv_dx_s"], -1.5)
            self.assertAlmostEqual(r["numerical_pa"], y / 10)
            self.assertAlmostEqual(r["mean_advection_pa"], -u * v)
            self.assertAlmostEqual(r["mean_total_pa"], modeled - u * v)
            self.assertAlmostEqual(r["measured_total_pa"], modeled - u * v)
            self.assertAlmostEqual(r["computed_downward_pa"], modeled - (x + 0.9 * y))
        first = summaries[0]
        self.assertEqual(first["count"], 8)
        self.assertIsNone(first["lip_shear_pa"])
        self.assertIsNone(first["lip_numerical_pa"])
        self.assertEqual(min(r["y"] for r in points if r["x"] == 0), 1.1)
        for r in summaries[1:]:
            self.assertEqual(r["count"], 19)
            self.assertAlmostEqual(r["u_rmse"], 0)
            self.assertAlmostEqual(r["v_rmse"], 0)
            self.assertAlmostEqual(r["shear_rmse_pa"], 0)
            self.assertAlmostEqual(r["lip_numerical_pa"], 0.1)
            self.assertAlmostEqual(r["lip_shear_pa"], r["measured_lip_shear_pa"])
            self.assertAlmostEqual(
                r["shear_integral_pa_h"], r["measured_shear_integral_pa_h"]
            )

    def test_all_windows_and_complete_accepted_clock(self):
        rows, points = self.check(1)
        first, last = rows[0], rows[-1]
        self.assertEqual(len(rows), 20)
        self.assertEqual(len(points), 358)
        self.assertEqual(
            (
                first["start_s"],
                first["end_s"],
                first["first_step"],
                first["last_step"],
                first["retries"],
            ),
            (0, 1, 1, 3, 1),
        )
        self.assertEqual(
            (
                last["start_s"],
                last["end_s"],
                last["first_step"],
                last["last_step"],
                last["retries"],
            ),
            (1, 2, 4, 6, 0),
        )
        self.assertAlmostEqual(rows[1]["lip_u_m_s"] - rows[11]["lip_u_m_s"], 2.0)
        digest = first["clock_sha256"]
        self.assertTrue(all(r["clock_sha256"] == digest for r in rows + points))
        history(self.run, mode="donor", changed=True)
        other = self.check()[0][0]
        self.assertNotEqual(other["clock_sha256"], digest)
        self.assertEqual(other["mode"], "donor")
        self.assertEqual(other["scalar_x"], "limited")

    def test_multi_plane_local_stress_and_span_modulation(self):
        history(self.run, planes=5, modulation=0.25, disturbance=0.02)
        rows, points = self.check()
        self.assertEqual(rows[0]["inlet_amplitude"], 0.25)
        self.assertEqual(rows[0]["disturbance_m_s"], 0.02)
        for row in rows:
            self.assertAlmostEqual(row["shear_rmse_pa"], 0.002)
        for row in points:
            self.assertAlmostEqual(row["modeled_pa"] - row["measured_shear_pa"], 0.002)

    def test_persistent_inlet_seeds_only_u_in_the_absence_of_disturbance(self):
        history(self.run, planes=4, modulation=0.1)
        first = self.check()[0][0]
        self.assertAlmostEqual(first["initial_wake_rms_m_s"], 0.05)
        self.assertEqual(first["initial_v_rms_m_s"], 0)
        self.modify("transport", 0, "u_rms_m_s", 0)
        self.modify("transport", 0, "wake_rms_m_s", 0)
        with self.assertRaisesRegex(ValueError, "initial transport"):
            self.check()

    def test_shared_raw_station_values_are_checked_before_averaging(self):
        for table, index, key in (
            ("profiles", 0, "u"),
            ("profiles", NY, "v"),
            ("profiles", NY * 2, "u"),
            ("growth_profiles", -1, "v"),
            ("shear", 0, "centered_pa"),
            ("shear", NY - 1, "advective_pa"),
            ("growth_shear", -1, "centered_pa"),
        ):
            with self.subTest(table=table, index=index):
                history(self.run)
                self.modify(table, index, key, 999.0)
                with self.assertRaisesRegex(ValueError, "disagree"):
                    self.check()

    def test_malformed_clock_coordinates_or_fields_are_rejected(self):
        for table, index, key, value in (
            ("growth_profiles", 0, "j", LIP - 1),
            ("growth_profiles", -1, "u", "nan"),
            ("growth_profiles", 0, "x", 1),
            ("growth_profiles", -1, "step", 5),
            ("growth_shear", 0, "j", LIP),
            ("growth_shear", -1, "time", 1),
            ("growth_shear", 0, "y", 1),
            ("growth_shear", 0, "molecular_pa", -20.0),
            ("growth_shear", 0, "nu_t_m2_s", 0.005),
            ("growth_shear", 0, "dv_dx_s", "inf"),
            ("metadata", 0, "x_per_h", 3),
            ("transport", -1, "mode", "donor"),
            ("transport", -1, "disturbance_m_s", 0.01),
            ("scalar_transport", 0, "y", "limited"),
            ("budgets", 0, "dt", 0.1),
            ("budgets", -1, "attempts", 0),
            ("budgets", -1, "div_max", 1.0),
            ("walls", -1, "p_high", "nan"),
            ("inlet", 1, "y_low", -0.5),
            ("inlet_flux", 0, "omega_m3_s2", 8),
        ):
            with self.subTest(table=table, key=key):
                history(self.run)
                self.modify(table, index, key, value)
                with self.assertRaises(ValueError):
                    self.check(1)

    def test_inlet_modulation_must_explain_momentum_and_thickness(self):
        for table, index, key, value in (
            ("inlet_mode", 0, "factor", 1),
            ("inlet_mode", -1, "k", 2),
            ("inlet_mode", -1, "amplitude", 0.2),
            ("inlet_flux", 0, "momentum_x_n", 8),
            ("inlet_flux", 0, "momentum_thickness_m", 0),
        ):
            with self.subTest(key=key):
                history(self.run, planes=4, modulation=0.1)
                self.modify(table, index, key, value)
                with self.assertRaisesRegex(ValueError, "[Ii]nlet"):
                    self.check()
        history(self.run, planes=4, modulation=0.1)
        (self.run / "inlet_mode.csv").unlink()
        with self.assertRaisesRegex(ValueError, "Inlet flux"):
            self.check()

    def test_headers_and_trailing_or_missing_rows(self):
        for name in (
            "growth_shear",
            "growth_profiles",
            "profiles",
            "shear",
            "walls",
            "budgets",
            "transport",
            "scalar_transport",
            "inlet",
            "inlet_flux",
            "metadata",
        ):
            path = self.run / (name + ".csv")
            body = path.read_text()
            lines = body.splitlines(keepends=True)
            for variant in (body + lines[-1], "".join(lines[:-1]), "bad," + body):
                with self.subTest(table=name):
                    path.write_text(variant)
                    with self.assertRaises(ValueError):
                        self.check()
            path.write_text(body)

    def test_uncovered_heights_and_invalid_windows(self):
        for window in (0, -1, 1.0, True, 3):
            with self.assertRaisesRegex(ValueError, "Window"):
                self.check(window)
        self.ref[1] = self.ref[1][1:]
        with self.assertRaisesRegex(ValueError, "heights"):
            self.check()
        del self.ref[1]
        with self.assertRaisesRegex(ValueError, "stations"):
            self.check()

    def test_no_extrapolation_across_missing_shear_edges(self):
        # The first centre still covers the lowest measured velocity in both
        # cases. The nearest interior shear edge lies above the first point.
        for index, height in ((1, 0.125), (4, 1.125)):
            faces = list(FACES)
            faces[index] = height
            with patch(__name__ + ".FACES", tuple(faces)):
                history(self.run)
            with self.assertRaisesRegex(ValueError, "Uncovered position"):
                self.check()

    def test_cli_emits_consistent_columns_including_resolved_stress(self):
        for options, expected, key in (
            ([], 10, "lip_combined_shear_pa"),
            (["--points"], 179, "combined_shear_pa"),
        ):
            output = io.StringIO()
            with (
                patch.object(growth, "load", return_value=self.ref),
                redirect_stdout(output),
            ):
                solver.main([str(self.run), "ref", "--window", "2", *options])
            rows = list(csv.DictReader(io.StringIO(output.getvalue())))
            self.assertEqual(len(rows), expected)
            self.assertIn(key, rows[-1])
            self.assertNotIn(None, rows[-1])
            # Here the temporal U,V covariance is -2 m²/s² in every plane.
            self.assertAlmostEqual(
                float(rows[-1][key]),
                2 + float(rows[-1]["modeled_pa" if options else "lip_shear_pa"]),
            )

    def test_cli_emits_nothing_if_an_earlier_window_passes_but_later_data_fails(self):
        self.modify("growth_profiles", -1, "time", 100)
        output = io.StringIO()
        with (
            patch.object(growth, "load", return_value=self.ref),
            redirect_stderr(io.StringIO()),
            redirect_stdout(output),
            self.assertRaises(SystemExit) as raised,
        ):
            solver.main([str(self.run), "ref", "--window", "1", "--points"])
        self.assertEqual(raised.exception.code, 2)
        self.assertEqual(output.getvalue(), "")


if __name__ == "__main__":
    unittest.main()
