"""A direct face integral and controlled oblique-wave CSV measurements."""

import csv
from functools import lru_cache
import io
from itertools import product
import math
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import oblique_wave as wave


@lru_cache
def integrated_energy(n, nested, time):
    # Directly integrate each sine over its rectangle by differencing a
    # double antiderivative at the four corners. Each cell owns two halves.
    slabs = [(n, 0, n)]
    if nested:
        slabs = [(n//2, 0, n//8), (n, n//4, 3*n//4), (n//2, 3*n//8, n//2)]
    decay = math.exp(-14*(2*math.pi)**2*time/256)
    terms = []
    for m, first, stop in slabs:
        dx, dy, dz = (math.tau*k/m for k in (2, -1, 3))
        for i, j, k in product(range(first, stop), range(m), range(m)):
            base = dx*i + dy*j + dz*k + .37 - math.tau*(13/16)*time
            for angle, a, b, mean, amp in [(dx, dy, dz, 3/8, 1/8),
                                          (dy, dz, dx, 1/8, 1/16),
                                          (dz, dx, dy, 1/16, -1/16)]:
                for p in (base, base+angle):
                    value = (math.sin(p+a)+math.sin(p+b)-math.sin(p)-math.sin(p+a+b))/(a*b)
                    terms.append((mean+amp*decay*value)**2/(4*m**3))
    return math.fsum(terms)


def sample(mode="moment", backend="cpu-mg"):
    nested = mode != "uniform"
    exact = integrated_energy(16, nested, 1/128)
    ty, tz = (-2e-7, 3e-7) if mode == "moment" else (0., 0.)
    return dict(
        backend=backend, n=16, mode=mode, steps=16, time_s=1/128, dt_s=1/2048,
        rms_m_s=.002, max_m_s=.003, before_j=integrated_energy(16, nested, 0.),
        after_j=exact+1e-5, exact_after_j=exact,
        drift_x_ns=1e-5, drift_y_ns=ty+1e-16, drift_z_ns=tz-1e-16,
        transfer_x_ns=0., transfer_y_ns=ty, transfer_z_ns=tz,
        host_bytes=900000, device_bytes=210000 if backend == "cuda-mg" else 0,
    )


class WaveTests(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)

    def write(self, row, name="wave.csv"):
        path = self.folder/name
        with path.open("w", newline="") as stream:
            writer = csv.DictWriter(stream, fieldnames=row.keys())
            writer.writeheader()
            writer.writerow(row)
        return path

    def test_direct_face_energies_and_signed_drift_survive_combined_table(self):
        rows = [sample(), sample("uniform", "cuda-mg"), sample("zero-mean"),
                sample("skew"), sample("cycle", "cuda-mg"), sample("span"), sample("matched")]
        paths = [self.write(r, f"{i}.csv") for i, r in enumerate(rows)]
        for expected, path in zip(rows, paths, strict=True):
            actual = wave.load(path)
            self.assertEqual(actual, expected)
            for k in expected:
                self.assertIs(type(actual[k]), type(expected[k]))
        output = io.StringIO()
        with patch("sys.argv", ["oblique_wave", *map(str, paths)]), patch("sys.stdout", output):
            wave.main()
        self.assertEqual(list(csv.DictReader(io.StringIO(output.getvalue()))),
                         [{k: str(v) for k, v in row.items()} for row in rows])

    def test_no_physical_error_gate_or_normal_impulse_equality(self):
        row = sample()
        row.update(drift_x_ns=.1, rms_m_s=.3, max_m_s=.25, after_j=.15)
        self.assertEqual(wave.load(self.write(row)), row)

    def test_half_step_preserves_duration_and_requires_matching_schedules(self):
        row = dict(sample("damped"), steps=32, dt_s=1/4096)
        path = self.write(row)
        self.assertEqual(wave.load(path, steps=32), row)
        with self.assertRaisesRegex(ValueError, "Incorrect wave clock"):
            wave.load(path)
        with self.assertRaisesRegex(ValueError, "Incorrect wave clock"):
            wave.load(self.write(dict(row, time_s=1/256)), steps=32)

    def test_inconsistent_controls_quadrature_and_momentum_fail(self):
        for mode, change, reason in [
            ("moment", dict(backend="other"), "Unknown wave backend"),
            ("moment", dict(device_bytes=100), "device byte count"),
            ("moment", dict(host_bytes=-1), "integer for host_bytes"),
            ("moment", dict(n=24), "grid or mode"),
            ("invalid", {}, "grid or mode"),
            ("moment", dict(time_s=.008), "Incorrect wave clock"),
            ("moment", dict(dt_s=.001), "Incorrect wave clock"),
            ("moment", dict(steps=15), "Incorrect wave clock"),
            ("uniform", dict(before_j=sample()["before_j"]), "Incorrect sampled before_j"),
            ("moment", dict(exact_after_j=.09), "Incorrect sampled exact_after_j"),
            ("moment", dict(drift_z_ns=math.nan), "Nonfinite drift_z_ns"),
            ("moment", dict(transfer_y_ns=math.inf), "Nonfinite transfer_y_ns"),
            ("moment", dict(rms_m_s=.006), "Inconsistent RMS"),
            ("moment", dict(after_j=.09), "Kinetic energy"),
            ("moment", dict(drift_x_ns=.01), "Momentum drift"),
            ("moment", dict(transfer_x_ns=1e-6), "normal transfer"),
            ("moment", dict(transfer_y_ns=2e-7), "transverse momentum in y"),
            ("moment", dict(drift_z_ns=0.), "transverse momentum in z"),
            ("uniform", dict(drift_y_ns=1e-7), "transverse momentum in y"),
            ("zero-mean", dict(transfer_z_ns=-1e-6, drift_z_ns=-1e-6), "zero-mean transfer"),
            ("cycle", dict(transfer_y_ns=1e-6, drift_y_ns=1e-6), "cycle transfer"),
            ("span", dict(transfer_y_ns=1e-6, drift_y_ns=1e-6), "span transfer"),
            ("matched", dict(transfer_z_ns=-1e-6, drift_z_ns=-1e-6), "matched transfer"),
        ]:
            with self.subTest(change=change, mode=mode), self.assertRaisesRegex(ValueError, reason):
                wave.load(self.write(dict(sample(mode), **change)))

    def test_malformed_last_file_publishes_no_partial_table(self):
        first = self.write(sample())
        second = self.write(sample("uniform"), "trailing.csv")
        second.write_text(second.read_text()+"extra\n")
        output, error = io.StringIO(), io.StringIO()
        with patch("sys.argv", ["oblique_wave", str(first), str(second)]), \
                patch("sys.stdout", output), patch("sys.stderr", error), self.assertRaises(SystemExit) as status:
            wave.main()
        self.assertEqual(status.exception.code, 2)
        self.assertIn("one complete wave row", error.getvalue())
        self.assertEqual(output.getvalue(), "")
        first.write_text("backend,n,mode\n")
        with self.assertRaisesRegex(ValueError, "CSV header"):
            wave.load(first)


if __name__ == "__main__":
    unittest.main()
