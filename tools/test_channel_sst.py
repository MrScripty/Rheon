"""Independent SST limits, manufactured diffusion and a coarse regression."""

import csv
import json
import math
from pathlib import Path
import tempfile
import unittest

from channel_dns import Reference, Sample
import channel_sst as sst


def reference():
    # A knee inside the first cell separates point sampling, slab averaging
    # and the erroneous addition of within-slab mean variation to DNS k.
    y = (0.0, 1 / 16, 0.5, 1.0)
    return Reference(
        y,
        tuple(
            Sample(1 + 2 * g, 2 * g, 4 * g, 2 * g, -min(d, 1 - d))
            for d, g in zip(y, (0, 1, 1, 1), strict=True)
        ),
    )


def coarse():
    """U, k and omega from voxel_sst_channel 8 1 after 497 iterations.

    This intentionally under-resolved branch closes the finite-volume
    equations despite an unphysical peak in first-cell kinetic energy.
    """
    state = [
        (14.848114769074437, 106.56208280356347, 298.5527710874757),
        (15.258064985514782, 51.80375158686273, 126.0768060174818),
        (15.537099365347183, 32.761375997303325, 72.02978237107358),
        (15.749462313848248, 23.417094191051845, 47.38948312391104),
        (15.906953199503862, 18.251294002355596, 34.40981014930687),
        (16.01779483528275, 15.260993698823036, 27.148904486169936),
        (16.088125696461635, 13.585724178188622, 23.171052962773373),
        (16.12219002836624, 12.828529481293634, 21.39516799019428),
    ]
    nu = 1 / Reference.re_tau
    # Odd continuation about prescribed wall values, even at symmetry.
    ghost = [-state[0][0], -state[0][1], 2 * 800 * nu * 16**2 - state[0][2]]
    points = [ghost, *state, state[-1]]
    rows = []
    for j, (u, k, w) in enumerate(state):
        gradients = [4 * (b - a) for a, b in zip(points[j], points[j + 2], strict=True)]
        y = (j + 0.5) / 8
        rows.append(
            dict(
                n=8,
                re_tau=Reference.re_tau,
                bulk=Reference.bulk_plus,
                amplitude=1,
                iterations=497,
                residual=9.748934321772711e-11,
                wall_pa=1.3046979279534676,
                j=j,
                y=y,
                u=u,
                k=k,
                omega=w,
                **sst._closure(k, w, y, nu, *gradients),
            )
        )
    return rows


class EquationTests(unittest.TestCase):
    def test_strain_limiter_and_shared_production_cap(self):
        # F1 and F2 saturate at unity. The shear branch gives raw P=31,
        # while the cap gives 1.8 for the production used by both equations.
        t = sst._closure(2, 1, 0.1, 0.01, -50, 2, -5)
        self.assertEqual((t["f1"], t["f2"]), (1, 1))
        self.assertAlmostEqual(t["nu_t"], 0.0124)
        self.assertAlmostEqual(t["k_destruction"], 0.18)
        self.assertAlmostEqual(t["k_production"], 1.8)
        self.assertAlmostEqual(t["omega_production"], 1 / 0.0124)
        self.assertAlmostEqual(t["omega_destruction"], 0.075)
        self.assertEqual(t["cross_diffusion"], 0)
        self.assertAlmostEqual(t["k_diffusivity"], 0.01 + 0.85 * 0.0124)
        self.assertAlmostEqual(t["omega_diffusivity"], 0.01 + 0.5 * 0.0124)

    def test_blend_and_signed_cross_diffusion(self):
        for sign, arg in ((1, 0.02), (-1, 1 / 9)):
            t = sst._closure(1, 100, 1, 0.001, 0.5, 100 * sign, 100)
            f = math.tanh(arg**4)
            self.assertAlmostEqual(t["f1"], f)
            self.assertAlmostEqual(t["f2"], math.tanh((2 / 9) ** 2))
            self.assertAlmostEqual(t["cross_diffusion"], (1 - f) * sign * 171.2)
            self.assertAlmostEqual(
                t["omega_production"], (f * 5 / 9 + (1 - f) * 0.44) / 4
            )
            self.assertAlmostEqual(t["nu_t"], 0.01)
        # Zero cross gradient still leaves a 1e-10 denominator in F1.
        floor = sst._closure(1e-12, 1e-4, 1, 0.001, 0, 0, 0)
        self.assertAlmostEqual(floor["f1"], math.tanh(0.03424**4))

    def test_half_cell_wall_shared_faces_and_zero_centre_flux(self):
        # D=1 at the wall, D=2 on each interior face. A unit net source
        # gives exactly linear flux. The wall value is nonzero as for omega.
        q = [11.125, 11.21875, 11.28125, 11.3125]
        gradient, flux = sst._faces(q, [3, 1, 3, 1], 11, 1, 0.25)
        self.assertEqual(gradient, [1, 0.375, 0.25, 0.125, 0])
        self.assertEqual(flux, [1, 0.75, 0.5, 0.25, 0])
        for j in range(4):
            self.assertEqual(sst._balance(flux, j, 0.25, 3, 1, -1), 0)
        flux[2] += 0.25
        # Integrated balance is unchanged, both neighbouring cells fail.
        self.assertAlmostEqual(sst._balance(flux, 1, 0.25, 3, 1, -1), 1 / 11)
        self.assertAlmostEqual(sst._balance(flux, 2, 0.25, 3, 1, -1), 1 / 9)
        self.assertEqual(sst._balance([0, 0], 0, 1, 0), 0)


class HistoryTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.path = Path(tmp.name) / "coarse.csv"

    def write(self, rows, header=sst._HEADER):
        with self.path.open("w", newline="") as stream:
            writer = csv.DictWriter(stream, fieldnames=header)
            writer.writeheader()
            writer.writerows(rows)
        return self.path

    def test_balances_do_not_imply_accurate_turbulence(self):
        rows = sst.read(self.write(coarse()))
        s, profile = sst.analyse(rows, reference())
        self.assertAlmostEqual(s["wall_bias_pct"], 30.469792795346763)
        self.assertAlmostEqual(s["first_y_plus"], Reference.re_tau / 16)
        self.assertAlmostEqual(s["first_y_plus_actual"], 12.999191133661034)
        self.assertAlmostEqual(s["k_production"], 498.1398690189862)
        self.assertAlmostEqual(s["k_destruction"], 488.77630117397644)
        self.assertAlmostEqual(s["k_wall_flux"], 9.363567752169367)
        self.assertLess(s["k_budget_relative"], 1e-10)
        self.assertLess(s["stress_error_pa"], 3e-10)
        self.assertGreater(profile[0]["k"], 100)
        self.assertEqual(profile[0]["slab_u"], 2.5)
        self.assertEqual(profile[0]["slab_k"], 3)
        self.assertEqual(profile[0]["modeled_pa"], 0)
        self.assertEqual(profile[1]["ref_modeled_pa"], 0.125)
        self.assertEqual(profile[1]["face_y"], 0.125)
        self.assertAlmostEqual(profile[1]["total_pa"], 7 * s["wall_pa"] / 8)
        errors = [(p["k"] - p["slab_k"]) ** 2 for p in profile]
        self.assertAlmostEqual(
            s["k_relative_pct"], 100 * math.sqrt(sum(errors) / (9 + 7 * 16))
        )

    def test_reject_corrupt_history(self):
        for key, value in [
            ("u", math.inf),
            ("k", 0),
            ("omega", -1),
            ("nu_t", math.nan),
            ("amplitude", 0),
            ("iterations", 0),
            ("residual", 1e-7),
            ("j", 2),
            ("y", 0.123),
            ("wall_pa", -1),
            ("bulk", 16),
            ("f1", 1.1),
            ("re_tau", 180),
            ("n", 16),
            ("k_production", -1),
        ]:
            rows = coarse()
            rows[0][key] = value
            with self.subTest(key=key), self.assertRaises(ValueError):
                sst.read(self.write(rows))
        rows = coarse()
        for incomplete in (rows[:-1], rows + rows[:1], [], rows[::-1]):
            with self.assertRaises(ValueError):
                sst.read(self.write(incomplete))
        with self.assertRaises(ValueError):
            sst.read(self.write(rows, sst._HEADER[::-1]))

    def test_corrupted_terms_and_forged_residual(self):
        for key in (
            "nu_t",
            "k_diffusivity",
            "omega_production",
            "cross_diffusion",
            "f2",
        ):
            rows = coarse()
            rows[3][key] -= 0.001
            with self.subTest(key=key), self.assertRaisesRegex(ValueError, key):
                sst.analyse(rows, reference())
        for key, value, diagnostic in (
            ("residual", 0, "reported"),
            ("wall_pa", 1, "momentum"),
        ):
            rows = coarse()
            for r in rows:
                r[key] = value
            with self.subTest(key=key), self.assertRaisesRegex(ValueError, diagnostic):
                sst.analyse(sst.read(self.write(rows)), reference())

    def test_outputs_share_cases_and_validate_before_writing(self):
        out = self.path.parent / "summary"
        path = self.write(coarse())
        with self.assertRaisesRegex(ValueError, "duplicate"):
            sst.report([path, path], reference(), out)
        self.assertFalse(out.exists())
        sst.report([path], reference(), out)
        for file, length in (("summary.csv", 1), ("profiles.csv", 8)):
            with (out / file).open() as stream:
                rows = list(csv.DictReader(stream))
            self.assertEqual(len(rows), length)
            self.assertEqual({row["case"] for row in rows}, {"coarse"})
        page = (out / "index.html").read_text(encoding="utf8")
        for name in ("summary.csv", "profiles.csv"):
            self.assertIn(f'href="{name}"', page)
        self.assertNotIn("{{DATA}}", page)
        self.assertNotIn("src=", page)
        payload = page.split('id="data">', 1)[1].split("</script>", 1)[0]
        [case] = json.loads(payload)
        self.assertEqual(case["summary"]["case"], "coarse")
        self.assertEqual(len(case["samples"]), 8)
        for p, csv_row in zip(case["samples"], rows, strict=True):
            for key, value in p.items():
                self.assertEqual(value, float(csv_row[key]))

    def test_embedded_runs_stay_separate_and_cannot_close_script(self):
        name = "a</script><i>injected</i>"
        summary, rows = sst.analyse(coarse(), reference())
        cases = {key: dict(case=key, **summary) for key in ("a", name)}
        profiles = [dict(case=key, **p) for key in cases for p in rows]
        page = sst.render(cases, profiles)
        self.assertNotIn(name, page)
        payload = page.split('id="data">', 1)[1].split("</script>", 1)[0]
        a, b = json.loads(payload)
        self.assertEqual(b["summary"]["case"], name)
        self.assertEqual(len(a["samples"]), 8)
        self.assertEqual(a["samples"], b["samples"])
        cases["a"]["residual"] = math.nan
        with self.assertRaises(ValueError):
            sst.render(cases, profiles)

    def test_unreachable_case_metadata_and_input_output_collision(self):
        for key, value in (
            ("amplitude", 1e-320),
            ("iterations", 4001),
            ("re_tau", 181),
        ):
            rows = coarse()
            for row in rows:
                row[key] = value
            with self.subTest(key=key), self.assertRaises(ValueError):
                sst.read(self.write(rows))
        self.path = self.path.with_name("profiles.csv")
        path = self.write(coarse())
        original = path.read_bytes()
        with self.assertRaisesRegex(ValueError, "overwrite"):
            sst.report([path], reference(), path.parent)
        self.assertEqual(original, path.read_bytes())


if __name__ == "__main__":
    unittest.main()
