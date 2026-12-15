"""Local interpolation, independent integrals, clocks and fitted field caches."""

import math
from pathlib import Path
import tempfile
import unittest

try:
    import numpy as np

    import cut_prism_reference
    from prism_field import Case, Field, load, save, solve
except ModuleNotFoundError as error:
    if error.name not in ("numpy", "scipy"):
        raise
    Field = None


SHAPES = ("square", "diamond")
RADIUS = math.sqrt(2) / 8


def manufactured(shape, pressure, velocity, *, shift=0.0):
    case = Case(shape, 4, 12, 3.5, shift)
    model = case.model()
    p = pressure(*model.pressure_xy.T)
    u = np.concatenate(velocity(*model.velocity_xy.T))
    return Field(case, "ramp", model, p, u)


def zero(x, y):
    return np.zeros_like(x), np.zeros_like(y)


@unittest.skipIf(Field is None, "Requires NumPy and SciPy")
class InterpolationTests(unittest.TestCase):
    def test_broadcast_mapped_polynomials_and_mirror_symmetry(self):
        shift = -1 / 128
        center = 0.75 + shift
        x = np.array([0.0, 0.25, center - RADIUS / 3, center, center + 0.074, 2.0])
        y = np.array([0, 0.01, 0.197, 0.32, 0.68, 0.96, 1.0])[:, None]
        for shape in SHAPES:

            def level(x, y):
                if shape == "square":
                    return y
                return y / np.minimum(0.5, 0.5 - RADIUS + abs(x - center))

            def pressure(x, y):
                t = level(x, y)
                return 1 - x + (2 + x) * t

            def velocity(x, y):
                t = level(x, y)
                return (x * t - 2) ** 2, (1 - t) * (x**2 - t)

            field = manufactured(shape, pressure, velocity, shift=shift)
            wet_y = np.minimum(y, 1 - y)
            u, v = field.velocity(x, y)
            want_u, want_v = velocity(x, wet_y)
            np.testing.assert_allclose(
                field.sample(x, y), pressure(x, wet_y), atol=2e-14, rtol=0
            )
            np.testing.assert_allclose(u, want_u, atol=2e-14, rtol=0)
            np.testing.assert_allclose(
                v, np.where(y > 0.5, -want_v, want_v), atol=2e-14, rtol=0
            )

    def test_all_fitted_nodes_including_boundaries_reproduce_their_values(self):
        rng = np.random.default_rng(104)
        for shape in SHAPES:
            case = Case(shape, 5, 16, 4.0, 1 / 256)
            model = case.model()
            p = rng.standard_normal(len(model.pressure_xy))
            u = rng.standard_normal(2 * len(model.velocity_xy))
            field = Field(case, "hold", model, p, u)
            np.testing.assert_array_equal(field.sample(*model.pressure_xy.T), p)
            np.testing.assert_array_equal(
                np.concatenate(field.velocity(*model.velocity_xy.T)), u
            )

    def test_affine_pressure_drag_is_solid_volume_times_negative_gradient(self):
        for shape in SHAPES:
            field = manufactured(shape, lambda x, y: 2 - x, zero, shift=0.09375)
            self.assertAlmostEqual(field.pressure_n, 0.25**2, places=14)
            self.assertAlmostEqual(field.bands_n.sum(), field.pressure_n, places=14)

    def test_pressure_extension_at_dry_centres_and_nearest_face_ties(self):
        def pressure(x, y):
            return x + 3 * y

        square = manufactured("square", pressure, zero)
        x, y = [0.65, 0.86, 0.75, 0.75], [0.45, 0.55, 0.39, 0.5]
        np.testing.assert_array_equal(square.inside(x, y), True)
        np.testing.assert_allclose(
            square.sample(x, y),
            [0.625 + 1.35, 0.875 + 1.35, 0.75 + 1.125, 0.625 + 1.5],
            atol=1e-14,
            rtol=0,
        )
        np.testing.assert_allclose(
            square.sample(x, y, "mirror"),
            [0.6 + 1.35, 0.89 + 1.35, 0.75 + 1.08, 0.5 + 1.5],
            atol=1e-14,
            rtol=0,
        )
        diamond = manufactured("diamond", pressure, zero)
        for sign in (-1, 1):
            x = 0.75 + sign * RADIUS / 4
            y = 0.5 - RADIUS / 4
            for extension, factor in [("constant", 0.25), ("mirror", 0.5)]:
                expected = pressure(x + sign * factor * RADIUS, y - factor * RADIUS)
                self.assertAlmostEqual(
                    diamond.sample(x, y, extension), expected, places=14
                )
                self.assertAlmostEqual(
                    diamond.sample(x, 1 - y, extension), expected, places=14
                )
        self.assertAlmostEqual(
            diamond.sample(0.75, 0.5, "mirror"),
            pressure(0.75 - RADIUS, 0.5 - RADIUS),
            places=14,
        )

    def test_reject_invalid_request_or_interior_velocity_but_accept_wall_roundoff(self):
        field = manufactured("diamond", lambda x, y: x + y, zero)
        y = np.nextafter(0.5 - RADIUS, 0.5)
        self.assertFalse(field.inside(0.75, y))
        np.testing.assert_array_equal(field.velocity(0.75, y), 0.0)
        with self.assertRaisesRegex(ValueError, "Velocity requested inside"):
            field.velocity([0.2, 0.75], [0.15, 0.5])
        for x, y in [(0.0, np.nan), (np.inf, 0.0), (-0.1, 0.0), (1.0, 1.01)]:
            with self.assertRaisesRegex(ValueError, "finite coordinates"):
                field.sample(x, y)
        with self.assertRaisesRegex(ValueError, "pressure extension"):
            field.sample(0.3, 0.4, "unknown")


@unittest.skipIf(Field is None, "Requires NumPy and SciPy")
class ReferenceTests(unittest.TestCase):
    def test_both_windows_match_reference_wall_history_and_inlet_clock(self):
        for shape in SHAPES:
            args = shape, 3, 14, 3.5, 1 / 128
            fields = solve(*args)
            rows = cut_prism_reference.reference(*args)
            for key, inlet, half in [
                ("ramp", 0.125, rows[:7]),
                ("hold", 0.25, rows[7:]),
            ]:
                field = fields[key]
                bands = [[row[f"p{i}_n"] for i in range(8)] for row in half]
                np.testing.assert_allclose(
                    field.bands_n, np.mean(bands, axis=0), atol=2e-14, rtol=0
                )
                self.assertAlmostEqual(
                    field.pressure_n,
                    np.mean([r["pressure_n"] for r in half]),
                    places=13,
                )
                ux, _ = field.velocity(0.0, [0.0, 0.2, 0.5, 0.7, 1.0])
                np.testing.assert_allclose(ux, inlet, atol=2e-14, rtol=0)
                x = np.linspace(0.75 - 0.125, 0.75 + 0.125, 27) + args[-1]
                roof = (
                    0.375
                    if shape == "square"
                    else 0.5 - RADIUS + abs(x - 0.75 - args[-1])
                )
                np.testing.assert_allclose(
                    field.velocity(x, roof), 0.0, atol=2e-14, rtol=0
                )

    def test_reject_bad_shape_mesh_clock_and_shift(self):
        for args in [
            ("other", 2, 4),
            ("square", 1, 4),
            ("diamond", 3, 5),
            ("square", 2, 4, 3.5, 0.5),
        ]:
            with self.assertRaises(ValueError):
                solve(*args)

    def test_cache_is_deterministic_and_preserves_both_sampled_fields(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "fields.npz"
            for shape in SHAPES:
                fields = solve(shape, 3, 14, shift_m=1 / 128)
                save(path, fields)
                before = path.read_bytes()
                reopened = load(path)
                save(path, reopened)
                self.assertEqual(path.read_bytes(), before)
                points = ([0.0, 0.72, 0.8, 2.0], [0.21, 0.69, 0.29, 1.0])
                for name, field in fields.items():
                    replay = reopened[name]
                    self.assertEqual(replay.case, field.case)
                    self.assertEqual(replay.window, name)
                    np.testing.assert_array_equal(replay.bands_n, field.bands_n)
                    np.testing.assert_array_equal(
                        replay.sample(*points), field.sample(*points)
                    )
                    np.testing.assert_array_equal(
                        replay.velocity(*points), field.velocity(*points)
                    )

    def test_invalid_replacement_preserves_previous_cache(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "fields.npz"
            fields = solve("square", 3, 10)
            save(path, fields)
            before = path.read_bytes()
            with self.assertRaisesRegex(ValueError, "Mismatched prism"):
                save(path, dict(ramp=fields["hold"], hold=fields["ramp"]))
            fields["hold"].bands_n[3] = np.nan
            with self.assertRaisesRegex(ValueError, "Invalid hold fitted values"):
                save(path, fields)
            self.assertEqual(path.read_bytes(), before)
            self.assertEqual(list(path.parent.iterdir()), [path])

    def test_cache_rejects_wrong_members_version_shape_content_and_windows(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "fields.npz"
            save(path, solve("diamond", 3, 8))
            with np.load(path, allow_pickle=False) as data:
                cache = dict(data)
            for change, diagnostic in [
                (dict(extra=0), "Unexpected prism field members"),
                (dict(format="unknown"), "Unsupported prism field format"),
                (dict(divisions=3.0), "Invalid prism metadata divisions"),
                (
                    dict(ramp_pressure=cache["ramp_pressure"][:-1]),
                    "Invalid ramp fitted values",
                ),
                (
                    dict(hold_bands=cache["hold_bands"] + 1),
                    "Invalid hold pressure bands",
                ),
                (
                    dict(hold_velocity=cache["ramp_velocity"]),
                    "Invalid hold velocity constraints",
                ),
                (
                    dict(ramp_pressure=np.array([None], dtype=object)),
                    "Object arrays cannot be loaded",
                ),
            ]:
                np.savez(path, **(cache | change))
                with self.assertRaisesRegex(ValueError, diagnostic):
                    load(path)


if __name__ == "__main__":
    unittest.main()
