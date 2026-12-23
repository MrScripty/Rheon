"""Analytic validation of the measured-region comparison without network access."""

import math
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from backstep_reference import Friction, Pressure, ProfilePoint, Reference
import backstep_wake as wake


def example():
    # U=x*y, V=-y²/2 satisfy continuity; covariance varies with x.
    data = {
        x: tuple(
            ProfilePoint(y, x * y, -y * y / 2, 1, 1, -x * y / 100, 0, 0, 0, 0)
            for y in wake.HEIGHTS
        )
        for x in wake.STATIONS
    }
    return wake.Wake(
        Reference(
            tuple(Friction(x, x / 1000, 0) for x in wake.STATIONS),
            tuple(Pressure(x, x / 50, 0) for x in wake.STATIONS),
            (),
            {x: data[x] for x in (4, 6, 10)},
        ),
        data,
    )


def tabulate(ref):
    lines = []
    for n, x in enumerate(wake.STATIONS, 10):
        lines += [
            f"CASE R.ST0      Station= {n}",
            f"X/H= {x:.1f}",
            "alpha=0 deg.",
            "LR Y/H U/Ur V/Ur uu vv uv uuu uvv vuu vvv",
        ]
        for i, p in enumerate(ref.profiles[x], 2):
            lines.append(f"{i} {p.y} {p.u} {p.v} 1000 1000 {p.uv * 1000} 0 0 0 0")
    return "\n".join(lines).encode()


class WakeTests(unittest.TestCase):
    def test_signed_forces_and_continuity(self):
        for a, b in wake.REGIONS:
            for h in (0.1, 0.5, 1):
                mid = (a + b) / 2
                result = example().mean(a, b, h)
                self.assertAlmostEqual(result["observed_v"], -h * h / 2)
                self.assertAlmostEqual(result["observed_v_continuity"], -h * h / 2)
                self.assertAlmostEqual(result["observed_v_flat"], -h * h / 2 - 0.005)
                self.assertAlmostEqual(result["observed_v_slab_error"], 0)
                self.assertAlmostEqual(result["observed_advection_pa"], mid * h**3 / 2)
                self.assertAlmostEqual(result["observed_modeled_pa"], mid * h / 100)
                self.assertAlmostEqual(result["observed_wall_pa"], -mid / 2000)
                self.assertAlmostEqual(result["observed_floor_pressure_pa"], -h / 100)

    def test_vertical_interpolation_before_averaging_local_products(self):
        w = example()
        # Interior station, unequal X spacing, U and V correlated.
        for x in wake.STATIONS:
            w.profiles[x] = tuple(
                ProfilePoint(p.y, x * p.y, x * p.y, 1, 1, 0, 0, 0, 0, 0)
                for p in w.profiles[x]
            )
        r = w.mean(6, 10, 0.375)
        weights = [(6, 0.25), (6.5, 0.5), (7, 0.75), (8, 1.5), (10, 1)]
        self.assertAlmostEqual(
            r["observed_advection_pa"],
            -sum(dx * (x * 0.375) ** 2 for x, dx in weights) / 4,
        )
        self.assertAlmostEqual(r["observed_v"], 8 * 0.375)
        self.assertNotAlmostEqual(r["observed_advection_pa"], -(r["observed_v"] ** 2))

    def test_no_measured_velocity_below_coverage(self):
        row = example().mean(4, 6, 0.05)
        self.assertIsNone(row["observed_v"])
        self.assertIsNone(row["observed_advection_pa"])
        self.assertIsNone(row["observed_modeled_pa"])
        self.assertAlmostEqual(row["observed_floor_pressure_pa"], -0.0005)
        for args in [
            (6, 4, 0.5),
            (4, 10, 0.5),
            (4, 6, 0),
            (4, 6, 1.1),
            (4, 6, math.nan),
        ]:
            with self.assertRaises(ValueError):
                example().mean(*args)

    def test_only_parallel_profiles_and_overlapping_stations(self):
        w = example()
        data = tabulate(w)
        # Reference rows are recorded at the same precision as the source table.
        ref = Reference((), (), (), {})
        profiles = wake._parallel(data, ref)
        ref = Reference((), (), (), {x: profiles[x] for x in (4, 6, 10)})
        self.assertEqual(wake._parallel(data, ref), profiles)
        for damaged in (
            data.replace(b"alpha=0", b"alpha=6", 1),
            data.replace(b"X/H= 5.5", b"X/H= 5.6"),
            data.replace(b"2 0.1 0.4 ", b"2 0.1 0.5 ", 1),
            data.replace(b"2 0.1 ", b"2 0.2 ", 1),
            data.replace(b"1000 1000", b"nan 1000", 1),
            data[: len(data) // 2],
        ):
            with self.assertRaises(ValueError):
                wake._parallel(damaged, ref)

    def test_reject_altered_table(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root)
            (path / wake.FILE).write_bytes(tabulate(example()))
            with patch.object(
                wake.backstep_reference, "load", return_value=example().reference
            ):
                with self.assertRaisesRegex(ValueError, "SHA-256"):
                    wake.load(path)


if __name__ == "__main__":
    unittest.main()
