"""Independent two-slope moments, affine means, eligibility and power checks."""

import math
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest

try:
    import numpy as np

    import prism_wedge_work as wedge
    import prism_flux
    from test_prism_history import _write
    from test_prism_stage_work import _fixture
except ModuleNotFoundError as exc:
    if exc.name != "numpy":
        raise
    np = None


def _inputs(shift):
    n = 32
    center = 0.75 + shift / n
    case = SimpleNamespace(shape="diamond", steps=4, shift_m=shift / n)

    def velocity(x, y):
        # An affine combination of the distances on the two wet branches.
        d = (abs(x - center) + abs(y - 0.5) - math.sqrt(2) / 8) / math.sqrt(2)
        return 2 * d, 3 * d

    field = SimpleNamespace(
        case=case,
        x=np.array([0.0, center, 2.0]),
        t=np.array([0.0, 1.0]),
        velocity=velocity,
        window="hold",
    )
    ax, ay = (prism_flux._segments("diamond", n, center, k)[-1] for k in (0, 1))
    data = dict(
        n=np.full_like(ax, n),
        steps=np.full_like(ax, 4),
        shift_x_cells=np.full_like(ax, shift),
        ax=ax,
        ay=ay,
        hold_u=np.zeros_like(ax),
        hold_v=np.zeros_like(ay),
    )
    return data, field


@unittest.skipIf(np is None, "requires NumPy")
class WedgeTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.work = Path(directory.name) / "work.csv"
        self.history = Path(directory.name) / "history.csv"

    def case(self, shift=0.25, scheme="centered-wedge", clipped=False):
        patches, history = _fixture(32, shift, scheme=scheme)
        if clipped:
            for row in patches:
                if (row["i"], row["j"]) == (24, 21):
                    row["hold_w"] = 0.0
        _write(self.work, patches)
        _write(self.history, history)
        return self.work, self.history, *_inputs(shift)

    def test_aperture_moments_for_two_open_segments_and_closed_face(self):
        # [-.25,.75] excludes a strip of half width 1/8. The two open
        # triangles have widths 1/8 and 5/8 and equal absolute slope.
        radius = 4 * math.sqrt(2)
        length, d = wedge._face(32, radius - 0.125, -0.25)
        self.assertAlmostEqual(length, 0.75)
        self.assertAlmostEqual(d, (1 + 25) / 128 / (length * 32 * math.sqrt(2)))
        self.assertEqual(wedge._face(32, radius - 1, -0.25), (0.0, None))
        self.assertEqual(
            wedge._weights([(0.2, 0.2), (None, 0.2)])[1].tolist(), [0.5, 1.0]
        )

    def test_known_affine_profile_and_velocity_blend(self):
        work, history, data, field = self.case()
        # With the tip 1/4 cell right of the low X face, the closer
        # vertical opening sets the shared distance. The Y row blends
        # its shorter inner segment with the fully open outer face.
        f = 4 * math.sqrt(2) - 5
        near = (1.25 - f) / 2
        bottom = (0.75 - f) / 2
        top = 1 - f + (0.25**2 + 0.75**2) / 2
        high = (near - bottom) / (top - bottom)
        d = near / (32 * math.sqrt(2))
        for j in (10, 21):
            data["hold_u"][j, 24] = 2 * d
            data["hold_u"][j, 25] = 12
            data["hold_v"][j + int(j == 21), 24] = 3 * d / high
        rows = wedge.compare(work, history, data, field)
        row = rows["all"]
        for values in rows.values():
            for k in row:
                self.assertAlmostEqual(row[k], values[k])
        area = 2 * math.sqrt(2) * (0.25 + f) / 32
        self.assertEqual(row["active_patches"], 4)
        self.assertAlmostEqual(row["area_m2"], area)
        self.assertAlmostEqual(row["shear_n"], area / 2)
        self.assertAlmostEqual(row["shear_w"], 9 * area)
        self.assertAlmostEqual(row["lower_w"], area * d * 0.5 / 0.01)
        self.assertAlmostEqual(
            row["max_abs_shear_n"], area * math.sqrt(9 * 0.01 / (2 * d))
        )
        for key in ("", "ref_"):
            # Opposite Y tips cancel the mixed tangential product.
            self.assertAlmostEqual(row[key + "proxy_shear_n"], 0.01 * area)
            self.assertAlmostEqual(row[key + "proxy_w"], 0.01 * area * d * (4 + 9) / 2)

    def test_no_mixed_cells_and_ineligible_mixed_cells(self):
        aligned = wedge.compare(*self.case(0.0))["all"]
        self.assertFalse(any(aligned.values()))
        # Half-cell shift closes the inside Y face. Its outer counterpart
        # lies further away than either X mean. The intervals are disjoint.
        row = wedge.compare(*self.case(0.5, clipped=True))["all"]
        self.assertEqual(row["patches"], 4)
        self.assertGreater(row["shear_w"], 0)
        for key in ("eligible_patches", "active_patches", "lower_w", "ref_proxy_w"):
            self.assertEqual(row[key], 0)

    def test_only_active_stencil_requires_the_bound(self):
        with self.assertRaisesRegex(ValueError, "Insufficient stage work"):
            wedge.compare(*self.case(clipped=True))
        row = wedge.compare(*self.case(scheme="centered-corner", clipped=True))["two"]
        self.assertEqual(row["eligible_patches"], 4)
        self.assertEqual(row["active_patches"], 0)
        self.assertEqual(row["lower_w"], 0)
        self.assertGreater(row["ref_proxy_w"], 0)

    def test_reject_stale_mean_fields_or_apertures(self):
        work, history, data, field = self.case()
        for key, value in (
            ("steps", 8),
            ("shift_x_cells", -0.25),
            ("hold_u", math.nan),
            ("ax", 0.5),
        ):
            changed = dict(data)
            changed[key] = np.full_like(data[key], value)
            with self.assertRaises(ValueError):
                wedge.compare(work, history, changed, field)
        field.case.shift_m = -field.case.shift_m
        with self.assertRaisesRegex(ValueError, "matching diamond"):
            wedge.compare(work, history, data, field)
