"""Manufactured pressure and discrete gradients on a clipped diamond wall."""

import math
import unittest
from unittest.mock import patch

import numpy as np

import prism_corner_pressure as study
import prism_field
import prism_flux


_RADIUS = math.sqrt(2) / 8


def _fragments(center, n):
    # Walk each straight edge from a Y extremum to an X extremum. Split at
    # the grid lines crossed along either axis, independently of the driver.
    rows = []
    for sign_x in (-1, 1):
        for sign_y in (-1, 1):
            x = sign_x * (np.arange(2 * n + 1) / n - center)
            y = _RADIUS - sign_y * (np.arange(n + 1) / n - 0.5)
            cuts = np.unique(np.clip(np.r_[x, y], 0.0, _RADIUS))
            for mid, width in zip(
                (cuts[1:] + cuts[:-1]) / 2, np.diff(cuts), strict=True
            ):
                cx = center + sign_x * mid
                cy = 0.5 + sign_y * (_RADIUS - mid)
                row = np.zeros(19)
                row[:6] = (
                    int(cx * n),
                    int(cy * n),
                    cx,
                    cy,
                    sign_x * width,
                    sign_y * width,
                )
                rows.append(row)
    return np.array(rows)


def _fixture(shift_cells, kink=0.0):
    n = 64
    run = dict(shape="diamond", n=n, steps=8, shift_x_cells=shift_cells)
    center = 0.75 + shift_cells / n
    case = prism_field.Case("diamond", 4, 16, 1.0, shift_cells / n)
    model = case.model()
    x = model.pressure_xy[:, 0]
    # The change in slope at the first fitted knot falls within a wall
    # fragment. Centroid quadrature across that knot would lose accuracy.
    pressure = 2 - x + kink * np.maximum(x - center - _RADIUS / 8, 0)
    field = prism_field.Field(
        case, "hold", model, pressure, np.zeros(model.velocity_xy.size)
    )
    j, i = np.indices((n, 2 * n))
    x, y = (i + 0.5) / n, (j + 0.5) / n
    wet = abs(x - center) + abs(y - 0.5) + 1 / n > _RADIUS
    data = dict(
        i=i,
        j=j,
        wet=wet,
        ax=prism_flux._segments("diamond", n, center, 0)[-1],
        ay=prism_flux._segments("diamond", n, center, 1)[-1],
        hold_pa=field.sample(x, y) + 3 * x + 4 * y,
    )
    fragments = _fragments(center, n)

    def probe(driver, run, samples):
        patches = fragments.copy()
        i, j = patches[:, :2].T.astype(int)
        patches[:, 8] = -patches[:, 4] * samples[j, i]
        return patches

    return run, field, data, probe


class CornerPressureTests(unittest.TestCase):
    def test_signed_loads_and_partitions_at_aligned_and_shifted_tips(self):
        for shift in (0.0, -0.25, 0.25):
            for kink in (0.0, 0.5):
                with self.subTest(shift=shift, kink=kink):
                    run, field, data, probe = _fixture(shift, kink)
                    with patch.object(study.prism_pressure, "_probe", probe):
                        result = study.compare(None, run, field, data)
                    loads = result["loads"]
                    for region, length in (
                        ("all", 0.25),
                        ("fixed", 1 / 16),
                        ("two", 2 / 64),
                    ):
                        # Sum the two upstream minus the two downstream integrals.
                        w = length / math.sqrt(2)
                        exact = 2 * w**2 - kink * max(w - _RADIUS / 8, 0) ** 2
                        row = loads[region]
                        self.assertAlmostEqual(row["direct_n"], exact, places=13)
                        self.assertAlmostEqual(row["area_m2"], 4 * length, places=13)
                        self.assertAlmostEqual(
                            row["field_error_n"], row["solver_n"] - row["fitted_n"]
                        )
                        self.assertAlmostEqual(
                            row["sampling_error_n"], row["fitted_n"] - exact
                        )
                        self.assertAlmostEqual(row["error_n"], row["solver_n"] - exact)
                        for metric, value in row.items():
                            parts = [
                                loads[region + "_" + k][metric]
                                for k in ("mixed", "adjacent", "single")
                            ]
                            self.assertAlmostEqual(value, sum(parts), places=13)
                    self.assertEqual(loads["two_mixed"]["patches"], 4 if shift else 0)
                    self.assertEqual(loads["two_adjacent"]["patches"], 4)
                    self.assertGreater(loads["two_single"]["patches"], 0)

    def test_discrete_gradient_on_open_faces_excludes_exterior_boundaries(self):
        for shift in (0.0, -0.25, 0.25):
            run, field, data, probe = _fixture(shift)
            with patch.object(study.prism_pressure, "_probe", probe):
                g = study.compare(None, run, field, data)["gradients"]
            nx = np.count_nonzero(data["ax"][:, 1:])
            ny = np.count_nonzero(data["ay"][1:, :])
            self.assertEqual(g["all"]["faces"], nx + ny)
            self.assertAlmostEqual(
                g["all"]["rms_pa_m"], math.sqrt((9 * nx + 16 * ny) / (nx + ny))
            )
            self.assertAlmostEqual(g["all"]["peak_pa_m"], 4)
            x = (data["i"] + 0.5) / run["n"]
            y = (data["j"] + 0.5) / run["n"]
            exterior = abs(x - 0.75 - shift / run["n"]) + abs(y - 0.5) >= _RADIUS
            ex = np.count_nonzero(
                (data["ax"][:, 1:] > 0) & exterior[:, 1:] & exterior[:, :-1]
            )
            ey = np.count_nonzero(
                (data["ay"][1:, :] > 0) & exterior[1:, :] & exterior[:-1, :]
            )
            self.assertEqual(g["all"]["exterior_faces"], ex + ey)
            self.assertAlmostEqual(
                g["all"]["exterior_ref_rms_pa_m"], math.sqrt(ex / (ex + ey))
            )
            self.assertEqual(g["two"]["faces"], 40 if shift else 36)
            for region in ("fixed", "two"):
                row = g[region]
                self.assertLess(row["exterior_faces"], row["faces"])
                self.assertGreater(row["exterior_faces"], 0)
                parts = [
                    g[region + "_" + k]
                    for k in ("mixed", "adjacent", "single", "clear")
                ]
                self.assertEqual(row["faces"], sum(p["faces"] for p in parts))
                self.assertAlmostEqual(
                    row["rms_pa_m"] ** 2 * row["faces"],
                    sum(p["rms_pa_m"] ** 2 * p["faces"] for p in parts),
                )
            self.assertEqual(g["two_mixed"]["faces"], 8 if shift else 0)

    def test_incompatible_cases_and_inconsistent_references_are_rejected(self):
        run, field, data, probe = _fixture(0.25)
        with patch.object(study.prism_pressure, "_probe", probe):
            with self.assertRaisesRegex(
                ValueError, "^Expected a 45 degree diamond prism$"
            ):
                study.compare(None, dict(run, shape="square"), field, data)
            for change in (dict(shift_x_cells=-0.25), dict(steps=6)):
                with self.assertRaisesRegex(
                    ValueError, "^Mismatched fitted case or clock$"
                ):
                    study.compare(None, dict(run, **change), field, data)
            with self.assertRaisesRegex(ValueError, "^Inconsistent diamond aperture$"):
                study.compare(
                    None, run, field, dict(data, ax=np.zeros_like(data["ax"]))
                )
            with self.assertRaisesRegex(ValueError, "^Disconnected open face$"):
                study.compare(
                    None, run, field, dict(data, wet=np.zeros_like(data["wet"]))
                )
            field.bands_n[3] += 1
            with self.assertRaisesRegex(ValueError, "^Inconsistent outer bands$"):
                study.compare(None, run, field, data)
            field.bands_n[3] -= 1
            field.pressure_n += 1
            with self.assertRaisesRegex(ValueError, "^Inconsistent fitted pressure$"):
                study.compare(None, run, field, data)


if __name__ == "__main__":
    unittest.main()
