"""Independent slab updates and one-field corruptions of the channel CSV."""

import csv
import io
import math
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import stokes_channel as channel
import stokes_wall as wall


def cycle(n=32, steps=8, axis="x", backend="cpu-mg"):
    """Use the fixed profile with direct second differences and force work."""
    speed, lap, _ = wall.target(n)
    dt, h = 0.008 / steps, 1 / n
    mass, area = 40 * h**3, 20 * h**2

    def kinetic(u):
        return 0.5 * mass * sum(v**2 for v in u)

    rows = []
    for rule, c, bound in (("half-cell", 0.0, 24), ("quadratic", 0.5, 72)):
        u = [0.0] * n
        for k in range(steps):
            time = (k + 1) * dt
            a, b = math.tau * k / steps, math.tau * (k + 1) / steps
            mean = math.sin((a + b) / 2) * math.sin(math.pi / steps) * steps / math.pi
            # Exterior ghost values enforce the chosen derivative.
            left = -(1 + 3 * c) * u[0] + c * u[1]
            right = -(1 + 3 * c) * u[-1] + c * u[-2]
            low, high = 0.002 * (u[0] - left) / h, 0.002 * (u[-1] - right) / h
            halo = [left, *u, right]
            dv = [
                0.001 * dt / h**2 * (halo[i] + halo[i + 2] - 2 * u[i]) for i in range(n)
            ]
            v = [u[i] + dv[i] for i in range(n)]
            w = [
                v[i]
                + speed[i] * (math.sin(b) - math.sin(a))
                - 0.001 * dt * mean * lap[i]
                for i in range(n)
            ]
            error = [w[i] - speed[i] * math.sin(b) for i in range(n)]
            impulse = mass * (sum(w) - sum(v))
            loss = -mass * sum(u[i] * dv[i] for i in range(n))
            defect = abs(kinetic(v) - kinetic(u) + loss - kinetic(dv))
            rows.append(
                dict(
                    backend=backend,
                    n=n,
                    steps=steps,
                    axis=axis,
                    rule=rule,
                    step=k + 1,
                    iterations=0,
                    time_s=time,
                    amplitude=math.sin(b),
                    speed_rms_m_s=math.sqrt(sum(x**2 for x in error) / n),
                    speed_max_m_s=max(map(abs, error)),
                    normal_max_m_s=0,
                    cross_max_m_s=0,
                    low_pa=low,
                    high_pa=high,
                    low_exact_pa=-0.002 * 0.4876491587200469 * math.sin(a),
                    high_exact_pa=0.002 * 0.9299613208243976 * math.sin(a),
                    bound_s_inv=bound * 0.001 / h**2,
                    divergence_s_inv=0,
                    pressure_max_pa=0,
                    before_j=kinetic(u),
                    viscous_j=kinetic(v),
                    after_j=kinetic(w),
                    dissipation_w=loss / dt,
                    explicit_j=kinetic(dv),
                    body_j=kinetic(w) - kinetic(v),
                    before_ns=mass * sum(u),
                    after_ns=mass * sum(w),
                    body_ns=impulse,
                    impulse_defect_ns=abs(
                        mass * (sum(v) - sum(u)) + dt * area * (low + high)
                    ),
                    work_defect_j=defect,
                    viscous_defect_j=defect,
                )
            )
            u = w
    return rows


class ChannelTests(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)

    def write(self, rows, name="run.csv"):
        path = self.root / name
        with path.open("w", newline="") as stream:
            writer = csv.DictWriter(stream, rows[0].keys())
            writer.writeheader()
            writer.writerows(rows)
        return path

    def test_both_wall_rules_on_rotated_grids(self):
        cases = [
            (32, "x", "cpu-mg"),
            (64, "y", "cuda-mg"),
            (128, "z", "cpu-mg"),
            (256, "x", "cuda-mg"),
        ]
        paths = [
            self.write(cycle(n, 64, axis, backend), f"{n}.csv")
            for n, axis, backend in cases
        ]
        results = channel.summaries(channel.audit(paths))
        self.assertEqual(len(results), 8)
        for row in results:
            n = row["n"]
            self.assertIn((n, row["axis"], row["backend"]), cases)
            expected = wall.run(n, 64, row["rule"] == "quadratic")
            for k in ("speed_max_m_s", "high_wall_max_pa"):
                self.assertAlmostEqual(row[k], expected[k], delta=1e-16)

    def test_temporal_reductions(self):
        rows = cycle()
        results = channel.summaries(channel.audit([self.write(rows)]))
        for result, history in zip(results, (rows[:8], rows[8:]), strict=True):
            self.assertEqual(result["after_j"], history[-1]["after_j"])
            self.assertEqual(result["after_ns"], history[-1]["after_ns"])
            self.assertEqual(
                result["work_defect_j"], max(r["work_defect_j"] for r in history)
            )
            self.assertAlmostEqual(
                result["dissipation_j"],
                0.001 * sum(r["dissipation_w"] for r in history),
                delta=1e-22,
            )
            self.assertAlmostEqual(
                result["body_j"], sum(r["body_j"] for r in history), delta=1e-22
            )
            speeds = [r["speed_rms_m_s"] for r in history]
            stress = [r["low_pa"] - r["low_exact_pa"] for r in history]
            for name, values in (
                ("speed_rms_m_s", speeds),
                ("low_wall_rms_pa", stress),
            ):
                self.assertAlmostEqual(
                    result[name] ** 2, sum(x * x for x in values) / 8, delta=1e-22
                )

    def test_reversal_roundoff_and_exact_rest(self):
        # At 13 steps the two evaluation orders of the final phase
        # produce opposite signed sines within a few ulps of zero.
        rows = cycle(n=19, steps=13)
        audited = channel.audit([self.write(rows)])
        self.assertEqual(len(audited), 26)
        rows[13]["low_pa"] = 1e-19
        with self.assertRaisesRegex(ValueError, "line 15 — Wrong low_pa, expected "):
            channel.audit([self.write(rows)])

    def test_mutations(self):
        for key in (
            "time_s",
            "amplitude",
            "speed_rms_m_s",
            "speed_max_m_s",
            "low_pa",
            "high_pa",
            "low_exact_pa",
            "high_exact_pa",
            "bound_s_inv",
            "viscous_j",
            "after_j",
            "dissipation_w",
            "explicit_j",
            "body_j",
            "after_ns",
            "body_ns",
        ):
            with self.subTest(key=key):
                rows = cycle()
                rows[10][key] *= 0.9
                with self.assertRaisesRegex(
                    ValueError, f"line 12 — Wrong {key}, expected "
                ):
                    channel.audit([self.write(rows)])
        for key, replacement, reason in (
            ("step", 4, "Missing, repeated or out-of-order"),
            ("rule", "half-cell", "Missing, repeated or out-of-order"),
            ("axis", "y", "Changed backend, grid, steps or axis"),
            ("backend", "cuda-mg", "Changed backend, grid, steps or axis"),
            ("before_j", 0, "Discontinuous before_j"),
            ("before_ns", 0, "Discontinuous before_ns"),
            ("speed_rms_m_s", 0.1, "Velocity RMS exceeds its peak"),
            ("speed_max_m_s", -1, "Negative speed_max_m_s"),
            ("high_pa", "nan", "Nonfinite high_pa"),
            ("body_j", "1_2", "Malformed body_j"),
            ("n", "1.2", "Malformed n"),
            ("pressure_max_pa", 0.1, "Expected zero pressure_max_pa"),
            ("normal_max_m_s", 0.1, "Expected zero normal_max_m_s"),
            ("iterations", 1, "Expected zero iterations"),
            ("impulse_defect_ns", 1e-17, "Inconsistent impulse_defect_ns"),
            ("work_defect_j", 1e-19, "Inconsistent work_defect_j"),
            ("viscous_defect_j", 1e-19, "Inconsistent viscous_defect_j"),
        ):
            with self.subTest(key=key, replacement=replacement):
                rows = cycle()
                rows[10][key] = replacement
                with self.assertRaisesRegex(ValueError, f"line 12 — {reason}"):
                    channel.audit([self.write(rows)])

    def test_incomplete_duplicate_or_unstable(self):
        rows = cycle()
        for subset in (rows[:-1], rows[:8]):
            with self.assertRaisesRegex(
                ValueError, "Incomplete pair of channel cycles"
            ):
                channel.audit([self.write(subset)])
        path = self.write(rows)
        with self.assertRaisesRegex(ValueError, "Duplicate channel run"):
            channel.audit([path, path])
        with self.assertRaisesRegex(
            ValueError, "line 18 — Unstable or invalid strain bound"
        ):
            channel.audit([self.write(cycle(256, 16))])

    def test_cli_rejects_bad_second_file_before_writing(self):
        valid = self.write(cycle())
        bad = self.root / "bad.csv"
        bad.write_text(valid.read_text().replace("speed_max_m_s", "speed_max"))
        out, err = io.StringIO(), io.StringIO()
        with (
            patch("sys.argv", ["stokes_channel.py", str(valid), str(bad)]),
            patch("sys.stdout", out),
            patch("sys.stderr", err),
            self.assertRaises(SystemExit) as failure,
        ):
            channel.main()
        self.assertEqual(failure.exception.code, 2)
        self.assertEqual(out.getvalue(), "")
        self.assertIn("bad.csv line 1 — Invalid channel history header", err.getvalue())


if __name__ == "__main__":
    unittest.main()
