"""Independent checks of fluid depth, impulsive shear and timestep sensitivity."""

import csv
import io
import math
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from wall_strip_depth import main, plate, sweep, table, widths


# Mean and endpoint stress (Pa) from the Rust plate_sweep test, 128 cells
# per metre, split 32. Keep these independent of generated local files.
MEASURED = (
    (1/64, 48, 2.0105813686354761, .99047362477466983),
    (1/64, 96, 2.0106922513857448, .99273465853858034),
    (1/64, 192, 2.0107426480370014, .99597193399891926),
    (.16, 48, 2.0126881462230579, .99199755162854897),
    (.16, 96, 2.0127691283445950, .99742198982385066),
    (.16, 192, 2.0128049643501549, .99779319043951553),
    (.88, 48, 2.0175367095730965, 1.0002222171591879),
    (.88, 96, 2.0175630661917858, 1.0055181856606288),
    (.88, 192, 2.0175715279960960, 1.0058387217385087),
    (1., 48, 2.0178047091375007, 1.0010330555614291),
    (1., 96, 2.0178288507053348, 1.0063321548481872),
    (1., 192, 2.0178361949353008, 1.0066597392646599),
)


class DepthTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.path = Path(directory.name) / "plate.csv"

    def write(self, rows):
        with self.path.open("w", newline="") as stream:
            writer = csv.writer(stream)
            writer.writerow("case,method,edge,wet,split,steps,mean_pa,endpoint_pa,bulk_m_s,"
                            "momentum_error_pa_s,energy_error_j_m2".split(","))
            for wet, steps, mean, end in rows:
                writer.writerow(["impulse", "strip", 128, wet, 32, steps, mean, end, .97, 0., 0.])

    def test_transition_location_and_wet_mass(self):
        for wet, count in ((1/64, 1), (.16, 5), (.88, 28), (1., 32)):
            for parents in (3, 4, 6, 8):
                cells = widths(wet, parents)
                first_coarse = count + (parents-1)*32
                self.assertAlmostEqual(math.fsum(cells[:count]), wet/128)
                self.assertEqual(cells[count:first_coarse], [1/4096]*((parents-1)*32))
                self.assertEqual(cells[first_coarse:], [1/128]*(64-parents))
                self.assertAlmostEqual(math.fsum(cells), (63+wet)/128)

    def test_whole_sweep_matches_rust_and_keeps_the_original_reference(self):
        self.write(reversed(MEASURED))
        rows = sweep(self.path)
        self.assertEqual(len(rows), 48)
        self.assertIn("12 cases", table(rows))
        exact = .02/math.sqrt(math.pi*.01*.0125)
        for row in rows:
            self.assertAlmostEqual(row["mean_error"], row["mean_pa"]/(2*exact)-1)
            self.assertAlmostEqual(row["endpoint_error"], row["endpoint_pa"]/exact-1)
            self.assertLess(row["momentum_error_pa_s"], 1e-13)
            for key in ("rust_mean_delta_pa", "rust_endpoint_delta_pa"):
                if row["parents"] == 3:
                    self.assertLess(abs(row[key]), 1e-12)
                else:
                    self.assertIsNone(row[key])

    def test_time_and_transition_effects_are_distinguishable(self):
        self.write(MEASURED)
        output = io.StringIO()
        with patch("sys.argv", ["wall_strip_depth.py", str(self.path), "--csv"]), \
                patch("sys.stdout", output):
            main()
        rows = list(csv.DictReader(io.StringIO(output.getvalue())))

        def worst(key, depth, steps):
            return max(abs(float(r[key])) for r in rows if int(r["parents"]) == depth
                       and int(r["steps"]) == steps)

        self.assertGreater(worst("endpoint_error", 3, 192), .01)
        self.assertLess(worst("endpoint_error", 6, 192), .0001)
        self.assertLess(worst("mean_error", 6, 192), .00004)
        self.assertGreater(worst("endpoint_error", 8, 48), .005)
        self.assertLess(worst("endpoint_error", 8, 192), .0001)

    def test_missing_or_incompatible_baseline_is_rejected(self):
        self.write(MEASURED[1:])
        with self.assertRaisesRegex(ValueError, "Missing Rust impulse"):
            sweep(self.path)
        self.write([(1/64, 48, 2., 1.)])
        with self.assertRaisesRegex(ValueError, "differs from Rust"):
            sweep(self.path)
        for options in ((.5, 3, 48), (1., 64, 48), (1., 3, 0)):
            with self.assertRaises(ValueError):
                plate(*options)


if __name__ == "__main__":
    unittest.main()
