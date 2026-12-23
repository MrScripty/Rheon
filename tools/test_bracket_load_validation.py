"""Cross-check reference means, impulse resampling and regional signs."""

from copy import deepcopy
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from bracket_fitted_reference import simulate
import bracket_load_validation as study


def _signal(n):
    dt = 0.012 / n
    return [
        dict(
            time_s=(i + 1) * dt, dt_s=dt, **{k: float(i + 1) for k in study._COMPONENTS}
        )
        for i in range(n)
    ]


class LoadValidationTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        folder = TemporaryDirectory()
        cls.addClassCleanup(folder.cleanup)
        cls.path = Path(folder.name) / "trial.json"
        cls.raw = simulate(3, 5.0, 24, fields=cls.path.with_suffix(".npz"))
        cls.path.write_text(json.dumps(cls.raw, allow_nan=False))
        cls.ref = study.reference(cls.path)

    def test_overlap_preserves_impulses_even_for_unequal_clocks(self):
        # [0,3] and [3,6] cover 1.5 of the two-millisecond bins each.
        merged = study._coarsen(_signal(6), _signal(4))
        for key in study._COMPONENTS:
            for row, expected in zip(
                merged, [4 / 3, 8 / 3, 13 / 3, 17 / 3], strict=True
            ):
                self.assertAlmostEqual(row[key], expected)
        for invalid in (_signal(5), _signal(4)[1:], _signal(4)[:-1]):
            with self.assertRaises(ValueError):
                study._coarsen(_signal(6), invalid)

    def test_components_use_surface_traces_and_drag_uses_momentum(self):
        raw = deepcopy(self.ref)
        raw.update(edge=32, method="fixture")
        result = study.compare(raw, self.ref)
        for w in ("ramp", "hold"):
            row = result[w]
            self.assertEqual(row["sum_abs_local_n"], 0)
            for key in ("pressure_n", "shear_n", "momentum_n"):
                self.assertAlmostEqual(row[key]["bias_pct"], 0)
            self.assertNotEqual(row["drag_n"]["error_n"], 0)
            self.assertEqual(row["drag_n"]["target_n"], raw[w]["momentum_n"])
            self.assertEqual(row["surface_gap_n"], 0)

    def test_cancellation_within_one_face(self):
        case = deepcopy(self.ref)
        case.update(edge=32, method="fixture")
        face = next(iter(case["hold"]["by_face_region"].values()))
        face["interior"]["drag_n"] += 0.01
        face["convex_edge"]["drag_n"] -= 0.01
        result = study.compare(case, self.ref)["hold"]
        self.assertAlmostEqual(result["sum_abs_local_n"], 0.02)
        self.assertEqual(result["surface_gap_n"], 0)
        face["interior"]["area_m2"] *= 0.5
        with self.assertRaises(ValueError):
            study.compare(case, self.ref)

    def test_reject_nonfinite_data_wrong_clock_and_unmatched_fields(self):
        for edit in (
            lambda r: r["rows"][0].update(momentum_n=float("nan")),
            lambda r: r["rows"][1].update(dt_s=0.1),
            lambda r: r["hold"].update(shear_n=0.1),
            lambda r: r.update(first_mm=4.0),
            lambda r: r.update(inertia_m3=float("inf")),
            lambda r: r.update(inertia_m3=0),
            lambda r: r.update(first_mm=0.5),
            lambda r: r["rows"][0].update(closure_n=1.0),
        ):
            raw = deepcopy(self.raw)
            edit(raw)
            self.path.write_text(json.dumps(raw))
            with self.assertRaises(ValueError):
                study.reference(self.path)
        self.path.write_text(json.dumps(self.raw))
