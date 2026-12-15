"""Independent pressure integrals and failure isolation for the bracket sweep."""

from itertools import product
import json
import math
import unittest

import pressure_field as pf


def direct_reaction(n, shift, field):
    """Small explicit Cartesian reference, with exterior pressure terms.

    Integrate wet volume by subtracting the full bounding box then restoring
    the rectangular notch. Test face corners against the L-shaped extrusion.
    """
    cells = range(n)
    x0, x1, xmax = (v*n + shift for v in (21, 42, 79))
    y0, y1, ymax = 21*n, 42*n, 79*n
    z0, z1 = 28*n, 72*n

    def length(a, b, i):
        return max(0, min(b, i*100+100) - max(a, i*100))

    def wet(i, j, k):
        xy = length(x0, xmax, i)*length(y0, ymax, j)
        notch = length(x1, xmax, i)*length(y1, ymax, j)
        return (1-(xy-notch)*length(z0, z1, k)/1e6)/n**3

    def solid(x, y, z):
        return (x0 <= x <= xmax and y0 <= y <= ymax and z0 <= z <= z1
                and (x <= x1 or y <= y1))

    def closed(face, axis):
        corners = [(0, 1) if d != axis else (0,) for d in range(3)]
        return all(solid(*(100*(a+b) for a, b in zip(face, v))) for v in product(*corners))

    p = {q: pf.pressure(field, *((j+.5)/n for j in q)) for q in product(cells, repeat=3)}
    forces, blocked, losses = [], [], []
    for d in range(3):
        active, halves, missing = [], [], []
        for q, center in p.items():
            volume = wet(*q)
            if not volume:
                continue
            for sign in (-1, 1):
                next_cell = list(q)
                next_cell[d] += sign
                if tuple(next_cell) not in p:
                    active.append(-sign*center/n**2)
                    continue
                jump = sign*(p[tuple(next_cell)] - center)
                half = .5*volume
                if closed(q if sign < 0 else next_cell, d):
                    halves.append(half)
                    missing.append(-half*n*jump)
                else:
                    active.append(half*n*jump)
        forces.append(math.fsum(active))
        blocked.append(math.fsum(halves))
        losses.append(math.fsum(missing))
    return forces, blocked, losses


class ReferenceTests(unittest.TestCase):
    def test_equal_face_positions_and_resolution_trend(self):
        scan = pf.density_scan("quadratic")
        curve = {row["n"]: row["error_n"] for row in scan["applied_error_l2_n"]}
        self.assertEqual(set(curve), set(range(32, 257)))
        self.assertEqual(scan["matched_pairs"], 125)
        self.assertEqual(scan["matched_decreases"], 125)
        self.assertGreater(scan["adjacent_increases"], 0)
        self.assertGreater(curve[128], curve[96])
        self.assertGreater(curve[256], curve[192])
        for n in range(32, 157):
            a, b = pf.Bracket(n, 0), pf.Bracket(n+100, 0)
            for first, second in zip(a.faces(), b.faces(), strict=True):
                self.assertEqual(first[2] % 100, second[2] % 100)
            self.assertLess(curve[n+100], curve[n])
        rms = [row["rms_n"] for row in scan["bands"]]
        self.assertTrue(rms[0] > rms[1] > rms[2])

    def test_box_face_integration_matches_volume_integral_of_gradient(self):
        for shift in (0., .72/96, -.72/128):
            result = pf.exact("quadratic", shift)
            # The integral of an affine gradient needs only the two box
            # volumes and their midpoints.
            def gradient(x, y):
                return (1.1 + 1.5*x + .23*y + .47*.5,
                        -.43 - 1.1*y + .23*x - .31*.5,
                        .61 + .7*.5 - .31*y + .47*x)

            shelf = gradient(.50 + shift, .315)
            upright = gradient(.315 + shift, .605)
            for f, a, b in zip(result, shelf, upright, strict=True):
                self.assertAlmostEqual(f, -.21*.44*(.58*a + .37*b), places=14)

    def test_grouped_links_match_direct_wet_cell_sums_with_exterior_pressures(self):
        for shift, field in ((0, "affine"), (-36, "quadratic"), (28, "quadratic")):
            # At -0.36 cell the upstream face coincides with a grid plane.
            got = pf.Bracket(16, shift/100).reaction(field)
            explicit = direct_reaction(16, shift, field)
            for a, b in zip(got, explicit, strict=True):
                for x, y in zip(a, b, strict=True):
                    self.assertAlmostEqual(x, y, places=13)


def synthetic_log():
    # Construct consistent output to exercise the reader and reporting.
    # The synthetic region partition only tests accounting. It cannot
    # establish the assignment of real patches to wall-strip regions.
    lines = ["test bracket_pressure_balance_density_sweep ... ", ",".join(pf.HEADER)]
    for n, shift in pf.CASES:
        bracket = pf.Bracket(n, shift)
        for field in pf.FIELDS:
            exact = pf.exact(field, shift/n)
            cell, linear = bracket.surface(field)
            applied, _, _ = bracket.reaction(field)
            for label, area in zip(pf.REGIONS, (pf.AREA, .5, .5, pf.AREA-1), strict=True):
                parts = 1 if label == "total" else 3
                loads = [x/parts for x in (*cell, *linear, *exact, *applied)]
                values = ("BALANCE", n, shift, field, label, 3*n*n//parts,
                          area, area, *exact, *loads)
                lines.append(",".join(map(str, values)))
    return lines + ["ok", "test result: ok. 1 passed; 0 failed; 0 ignored;"]


class LogTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.lines = synthetic_log()

    def changed(self, field, value, rows=(2,)):
        lines = self.lines.copy()
        for i in rows:
            data = lines[i].split(",")
            index = pf.HEADER.index(field)
            data[index] = str(value(data[index]) if callable(value) else value)
            lines[i] = ",".join(data)
        return lines

    def test_signed_si_errors_and_unshifted_orders(self):
        report = pf.compare(pf.measurements("\n".join(self.lines)))
        json.dumps(report, allow_nan=False)
        self.assertEqual(len(report["cases"]), 22)
        self.assertEqual(len(report["unshifted_spatial"]), 12)
        first = report["cases"][0]
        applied = first["methods"]["applied"]
        # For an affine field the entire applied error is the half-volume
        # omitted by each closed link, multiplied by the negative gradient.
        expected = [-v*g for v, g in zip(first["blocked_half_m3"], (1.1, -.43, .61))]
        for error, ref in zip(applied["error_n"], expected, strict=True):
            self.assertAlmostEqual(error, ref, places=13)
        self.assertAlmostEqual(applied["error_l2_n"], math.hypot(*expected))
        for row in report["unshifted_spatial"]:
            self.assertIsNone(row["order"]["quadratic"])
            self.assertLess(row["coarse_n"], row["fine_n"])

    def test_requires_successful_header_complete_unique_rows_and_finite_values(self):
        for lines, reason in [
            (self.lines[:-1], "completed successful"),
            (self.lines + ["test result: FAILED."], "Failed Rust"),
            (self.lines[:1] + self.lines[2:], "BALANCE header"),
            (self.lines[:2] + self.lines[3:], "Missing row"),
            (self.lines[:3] + self.lines[2:], "Repeated case"),
            (self.lines[:2] + ["BALANCE,32"] + self.lines[3:], "Malformed"),
            (self.changed("offset_x_cells", .5), "Unexpected case"),
            (self.changed("n", 160), "Unexpected case"),
            (self.changed("field", "cubic"), "Unexpected case"),
            (self.changed("region", "unknown"), "Unexpected case"),
            (self.changed("cell_y_n", "NaN"), "Nonfinite"),
            (self.changed("linear_z_n", "1e999"), "Nonfinite"),
            (self.changed("patches", -1), "Invalid patch count"),
            (self.changed("area_m2", 6.), "Invalid patch count"),
            (self.changed("quadratic_area_m2", 1.), "quadratic coverage"),
            (self.lines[:3] + [self.lines[3].replace(",0.5,0.5,", ",0.49,0.49,")]
             + self.lines[4:], "wall strip footprint"),
        ]:
            with self.subTest(reason=reason), self.assertRaisesRegex(ValueError, reason):
                pf.measurements("\n".join(lines))

    def test_partition_and_independent_total_failures(self):
        for lines, reason in [
            (self.changed("patches", 2000), "Patch counts"),
            (self.changed("exact_z_n", 0., (4,)), "exact load"),
            (self.changed("applied_y_n", 0., (3,)), "regional applied"),
            (self.changed("applied_x_n", 0., range(2, 6)), "applied x force"),
            (self.changed("cell_x_n", 0., range(2, 6)), "cell x force"),
            (self.changed("linear_y_n", 0., range(6, 10)), "linear y force"),
            (self.changed("quadratic_z_n", 0., range(6, 10)), "quadratic z force"),
            (self.changed("patches", lambda p: int(p)+1, (6, 7)), "Geometry changed"),
        ]:
            with self.subTest(reason=reason), self.assertRaisesRegex(ValueError, reason):
                pf.compare(pf.measurements("\n".join(lines)))


if __name__ == "__main__":
    unittest.main()
