"""Offline tests for plate spacing and face/cell sampling."""

import hashlib
import math
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import plate_reference as dns
import plate_stations


def _table(theta=600, delta=900, speed=20, v_edge=0.004, height=10240):
    lines = [
        rf"% Re_{{\theta}} = {theta}",
        rf"% Re_{{\delta^*}} = {delta}",
        r"% Re_{\tau} = 128",
        f"% H_{{12}} = {delta / theta:.6f}",
        f"% c_f = {2 / speed**2}",
    ]
    for j in range(513):
        y = (2.5 if j == 2 else j) * height / (512 * speed)
        u = speed * j / 512
        r = min(j, 3)
        lines.append(
            f"{y / 128} {y} {u} {r} {2 * r} {3 * r} 0 0 0 0 0 0 0 {v_edge * u} 0 0 0"
        )
    return "\n".join(lines).encode("ascii")


def _load(*tables):
    with TemporaryDirectory() as tmp:
        directory = Path(tmp)
        pins = {}
        for i, table in enumerate(tables):
            name = f"{i}.prof"
            (directory / name).write_bytes(table)
            pins[name] = hashlib.sha256(table).hexdigest()
        with patch.object(dns, "_DIGEST", pins):
            return plate_stations.load(directory)


class PlateStationTests(unittest.TestCase):
    def test_cumulative_distance_from_changing_then_constant_growth_rates(self):
        # H12 rounds to 1.5. The extra 0.0003 must come from the delta* header.
        inlet, middle, last = _load(
            _table(),
            _table(800, 1200.0003, speed=40, v_edge=0.002),
            _table(1000, 1500.0003, speed=40, v_edge=0.002),
        )
        self.assertEqual((inlet.rex, inlet.rex_cf), (0, 0))
        self.assertEqual(middle.profile.re_theta, 800)
        self.assertAlmostEqual(middle.v_edge, 0.002)
        # The edge velocity halves, while Cf falls by a factor of four.
        self.assertAlmostEqual(middle.rex, 150000.15 * math.log(2))
        self.assertAlmostEqual(middle.rex_cf, 320000 / 3 * math.log(4))
        self.assertAlmostEqual(last.rex - middle.rex, 150000)
        self.assertAlmostEqual(last.rex_cf - middle.rex_cf, 320000)

    def test_si_face_velocity_and_piecewise_linear_nodal_energy(self):
        (s,) = _load(_table())
        self.assertEqual(s.v_at(0), 0)
        self.assertAlmostEqual(s.v_at(1.75), 1.5 * 0.004 / 512)
        self.assertAlmostEqual(s.v_at(512), 0.004)
        # k/(7/400) at y+ = 0, 1, 2.5 is 0, 1, 4. Integrate from 0.5
        # through 1 to 1.75, where the respective values are 0.5, 1, 2.5.
        self.assertAlmostEqual(s.k_slab(0.5, 1.75), 1.35 * 7 / 400)
        self.assertAlmostEqual(s.k_slab(1, 2.5), 2.5 * 7 / 400)
        for y in [-1, 513, math.nan]:
            with self.assertRaisesRegex(ValueError, "tabulated range"):
                s.v_at(y)
        for bounds in [(-1, 1), (2, 2), (0, 513), (0, math.nan)]:
            with self.assertRaisesRegex(ValueError, "positive interval"):
                s.k_slab(*bounds)

    def test_invalid_continuity_assumptions(self):
        for table, reason in [
            (_table(700, 1050, height=11000), "common KTH DNS top height"),
            (_table(700, 1050, v_edge=0), "positive KTH DNS top velocity"),
            (_table(700, 900), "increasing KTH DNS displacement thickness"),
        ]:
            with self.assertRaisesRegex(ValueError, reason):
                _load(_table(), table)

    def test_changed_rms_invalidates_the_pin(self):
        with TemporaryDirectory() as tmp:
            data = _table()
            pins = {"inlet.prof": hashlib.sha256(data).hexdigest()}
            (Path(tmp) / "inlet.prof").write_bytes(data.replace(b"1 2 3", b"2 2 3", 1))
            with patch.object(dns, "_DIGEST", pins):
                with self.assertRaisesRegex(ValueError, r"inlet\.prof.*SHA-256"):
                    plate_stations.load(Path(tmp))


if __name__ == "__main__":
    unittest.main()
