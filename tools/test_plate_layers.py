"""Independent momentum and timing checks for the finite plate audit."""

from contextlib import redirect_stdout
import csv
from dataclasses import replace
from io import StringIO
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from bracket_layer import Column
import plate_layers as audit
from plate_layers import Case, Sample
import plate_transition_reference as wall


CUT = Case(128, 32, 0.16, 24, "taper")
FULL = Case(64, 32, 0.5, 24, "ordinary")


def drive(q):
    return 0.1 * q * q * (3 - 2 * q) if q < 1 else 0.1


def primitive(q):
    return 0.1 * (q**3 - q**4 / 2) if q < 1 else 0.1 * (q - 0.5)


def column_history(c):
    """Advance the entire 1D column using exact polynomial time integrals."""
    rule = {"ordinary": "full-cell", "average": "average", "planar": "planar"}
    column = Column(c.n, c.wet, rule[c.method])
    for i in range(c.steps):
        a, b = 2 * i / c.steps, 2 * (i + 1) / c.steps
        mean = (primitive(b) - primitive(a)) / (b - a)
        applied, _, _ = column.step(
            0.012 / c.steps, mean - drive(a), drive(b) - drive(a)
        )
        yield Sample(applied, column.traction(), tuple(column.velocity[:3]), 0, 0.2)


def reference_history(c):
    """Closed-form wall stresses and independent half-space velocity means."""
    dt = 0.012 / c.steps
    edges = (0, c.wet / c.n, (1 + c.wet) / c.n, (2 + c.wet) / c.n)
    previous = 0
    for step in range(1, c.steps + 1):
        t = step * dt
        total = wall.cumulative_impulse_pa_s(t)
        u = tuple(wall.cell_average_m_s(t, a, b) for a, b in zip(edges, edges[1:]))
        yield Sample((total - previous) / dt, wall.shear_pa(t), u, 0, 0.2)
        previous = total


class MomentumTests(unittest.TestCase):
    def test_effective_flux_includes_only_wall_loads_beyond_each_plane(self):
        # Set mu/h=1. The half-wet harmonic link has stiffness 2/3.
        # For the planar rule and velocities (3,-1,2), the signed wall
        # loads distributed to the three layers are (10/3,-7/3,2).
        cases = [
            ("full-cell", (3, -1, 2), (-1, -11 / 3, 3), (-8 / 3, 3)),
            ("planar", (3, -1, 2), (3, -3, 5), (-8 / 3, 3)),
            # Exact means of y and y² over [0,.5],[.5,1.5],[1.5,2.5].
            ("average", (1 / 4, 1, 2), (1, 1, 1), (1 / 2, 1)),
            ("average", (1 / 12, 13 / 12, 49 / 12), (0, 13 / 45, 58 / 15), (2 / 3, 3)),
        ]
        for rule, u, expected, interior in cases:
            with self.subTest(rule=rule, velocity=u):
                flux, bulk = audit.direct_flux(Column(64, 0.5, rule, mu=1 / 64), u)
                for a, b in zip(flux + bulk, expected + interior, strict=True):
                    self.assertAlmostEqual(a, b, delta=2e-15)

    def test_alternating_signed_flux_is_recovered_through_ramp_and_hold(self):
        # At unit density an upper stress adds momentum, a lower stress
        # removes it. Impose signed, constant stresses on all four planes.
        stresses = (0.001, -0.0007, 0.0004, -0.0012)
        masses = (0.16 / 128, 1 / 128, 1 / 128)
        samples = []
        for step in range(1, 25):
            t = 0.0005 * step
            u = tuple(
                drive(t / 0.006) + t * (stresses[i + 1] - stresses[i]) / m
                for i, m in enumerate(masses)
            )
            samples.append(Sample(stresses[0], 0.002, u, 0, 0.2))
        for row in audit.trace(CUT, samples):
            for i, stress in enumerate(stresses):
                self.assertAlmostEqual(row[f"flux{i}_pa"], stress, delta=5e-15)
            for i in range(3):
                self.assertAlmostEqual(
                    row[f"lower{i}_m_s"] + row[f"upper{i}_m_s"],
                    row[f"u{i}_m_s"] - row[f"exact{i}_m_s"],
                    delta=5e-14,
                )

    def test_half_space_closes_every_depth_and_separates_the_two_windows(self):
        for c in (CUT, replace(CUT, wet=1.0, n=64, steps=48)):
            exact = list(reference_history(c))
            for row in audit.trace(c, exact):
                for i in range(4):
                    self.assertAlmostEqual(row[f"defect{i}_pa_s"], 0, delta=2e-17)
                    self.assertAlmostEqual(
                        row[f"flux{i}_pa"], row[f"target{i}_pa"], delta=2e-14
                    )
            biased = [
                replace(
                    r,
                    applied=r.applied * (0.75 if i < c.steps // 2 else 1.25),
                    endpoint=0.9 * r.endpoint,
                )
                for i, r in enumerate(exact)
            ]
            summary = audit.summarize(c, list(audit.trace(c, biased)), {})
            for name, expected in (
                ("ramp", -25),
                ("hold", 25),
                ("applied", 25),
                ("endpoint", 10),
            ):
                self.assertAlmostEqual(summary[f"{name}_pct"], expected)
            self.assertAlmostEqual(summary["u0_pct"], 0)

    def test_a_lateral_impulse_in_the_cut_layer_is_not_attributed_to_wall_stress(self):
        # The ordinary wall samples layer 1. An extra impulse in layer 0
        # changes neither that stress nor the prior velocities in the stencil.
        samples = list(column_history(FULL))
        before = list(audit.trace(FULL, samples))[-1]
        a, b, c = samples[-1].u
        du = 0.0002
        samples[-1] = replace(samples[-1], u=(a + du, b, c))
        after = list(audit.trace(FULL, samples))[-1]
        self.assertEqual(after["flux0_pa"], before["flux0_pa"])
        jump = 0.5 / 64 * du / 0.0005
        for plane in (1, 2):
            self.assertAlmostEqual(after[f"remainder{plane}_pa"], jump, delta=1e-14)
            resolved = after[f"bulk{plane}_pa"] + after[f"scatter{plane}_pa"]
            self.assertAlmostEqual(resolved, before[f"flux{plane}_pa"], delta=1e-14)
        self.assertAlmostEqual(after["upper0_m_s"] - before["upper0_m_s"], du)
        self.assertAlmostEqual(after["lower1_m_s"] - before["lower1_m_s"], -du / 2)

    def test_column_recovers_body_kicks_and_splits_space_time_and_input_errors(self):
        for mode in ("ordinary", "planar", "average"):
            c = replace(FULL, method=mode)
            rows = list(audit.trace(c, column_history(c)))
            for i, row in enumerate(rows):
                a, b = i / 12, (i + 1) / 12
                kick = 12 * (primitive(b) - primitive(a)) - drive(a)
                self.assertAlmostEqual(row["mean_kick_m_s"], kick)
                self.assertAlmostEqual(row["drive_m_s"], drive(b) - drive(a))
                for layer in range(3):
                    total = sum(
                        row[f"{term}{layer}_pa"]
                        for term in ("formula", "timing", "input", "remainder")
                    )
                    self.assertAlmostEqual(
                        total,
                        row[f"flux{layer}_pa"] - row[f"target{layer}_pa"],
                        delta=1e-14,
                    )
                    self.assertAlmostEqual(row[f"remainder{layer}_pa"], 0, delta=1e-14)
                if mode == "ordinary":
                    # The first full layer has its centre one h from the wall.
                    start = 0.0005 * i
                    k = 0.001 * 64
                    old = rows[i - 1]["u1_m_s"] if i else 0
                    reference = wall.cell_average_m_s(start, 0.5 / 64, 1.5 / 64)
                    tau = wall.shear_pa(start)
                    self.assertAlmostEqual(row["formula0_pa"], k * reference - tau)
                    self.assertAlmostEqual(
                        row["timing0_pa"], k * kick + tau - row["target0_pa"]
                    )
                    self.assertAlmostEqual(row["input0_pa"], k * (old - reference))


def records(case, samples, *, strips):
    key = f"{case.n},{case.lateral},{case.wet},{case.steps},{case.method}"
    for i, r in enumerate(samples, 1):
        values = (i, r.applied, r.endpoint, *r.u, r.transverse, r.stability)
        yield f"LAYER {key}," + ",".join(map(str, values))
    if strips:
        yield f"LAYER_SUM {key},0.2,1e-18,1e-15,1e-6,1e-9,1e-9,2e-5,-2e-5,0.002,1234"
    else:
        yield f"LAYER_SUM {key},0.2,1e-18,1e-15,1e-6,0,1e-9,0,0,0.002,0"


class LogTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.cut = list(records(CUT, reference_history(CUT), strips=True))
        cls.full = list(records(FULL, column_history(FULL), strips=False))

    def test_combined_cargo_output_and_mixed_trace_csv(self):
        lines = self.cut + self.full
        lines[0] = "test coupled::layers::layer_sweep ... " + lines[0]
        lines.insert(0, "running 1 test")
        lines.append("test result: ok")
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / "layers.log"
            path.write_text("\n".join(lines))
            a, b = audit.analyse([path])
            self.assertEqual(a["profile_scalars"], 1234)
            self.assertEqual(b["profile_scalars"], 0)
            self.assertAlmostEqual(a["applied_pct"], 0)
            buf = StringIO()
            with (
                patch("sys.argv", ["plate_layers", "--trace", str(path)]),
                redirect_stdout(buf),
            ):
                audit.main()
            rows = list(csv.DictReader(StringIO(buf.getvalue())))
            self.assertEqual(len(rows), CUT.steps + FULL.steps)
            self.assertEqual(rows[0]["formula0_pa"], "")
            self.assertEqual(rows[-1]["method"], "ordinary")
            self.assertAlmostEqual(float(rows[-1]["time_s"]), 0.012)
            self.assertAlmostEqual(float(rows[-1]["remainder0_pa"]), 0)

    def test_reject_interrupted_incomplete_rejected_and_failed_runs(self):
        lines = self.cut
        for invalid in (
            lines[:-1],
            lines[1:],
            lines[:-2] + lines[-1:],
            lines + lines[-1:],
            lines[:5] + self.full + lines[5:],
            lines + ["test result: FAILED. 1 failed"],
            lines + ["thread 'coupled::layers::layer_sweep' panicked at layers.rs"],
            ["LAYER_LIMIT 128,32,0.16,24,taper,1.03"],
        ):
            with self.assertRaises(ValueError):
                list(audit.parse(invalid))

    def test_reject_duplicate_cases_and_logs_without_measurements(self):
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / "run.log"
            path.write_text("running 0 tests")
            with self.assertRaisesRegex(ValueError, "No measurements"):
                audit.analyse([path])
            path.write_text("\n".join(self.cut))
            with self.assertRaisesRegex(ValueError, "Duplicate"):
                audit.analyse([path, path])

    def test_reject_invalid_fields_counts_and_balances(self):
        for lines, row, changes in (
            (
                self.cut,
                0,
                [
                    (0, "LAYER 33"),
                    (4, "unknown"),
                    (5, 2),
                    (6, "nan"),
                    (8, "-inf"),
                    (11, -1),
                    (12, 0),
                    (12, 1.01),
                    (12, "0.2,0"),
                ],
            ),
            (
                self.cut,
                -1,
                [
                    (5, 0.3),
                    (6, 1e-12),
                    (7, 1e-12),
                    (8, -1),
                    (9, -1),
                    (10, -1),
                    (13, "inf"),
                    (14, 0),
                    (14, 1.5),
                    (14, "1234,extra"),
                ],
            ),
            (self.full, -1, [(9, 0.1), (11, 0.01), (12, -0.01), (14, 1)]),
        ):
            for field, value in changes:
                altered = lines.copy()
                fields = altered[row].split(",")
                fields[field] = str(value)
                altered[row] = ",".join(fields)
                with (
                    self.subTest(row=row, field=field, value=value),
                    self.assertRaises(ValueError),
                ):
                    list(audit.parse(altered))

    def test_corrupted_explicit_stress_is_identified_at_the_correct_time(self):
        original = list(column_history(FULL))
        for field in ("applied", "endpoint"):
            samples = original.copy()
            samples[9] = replace(samples[9], **{field: 1.0})
            with self.assertRaisesRegex(ValueError, field):
                list(audit.trace(FULL, samples))


if __name__ == "__main__":
    unittest.main()
