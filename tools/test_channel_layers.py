"""Hand-integrated controls for nonuniform LM180 diagnostics."""

from contextlib import redirect_stderr, redirect_stdout
import csv
import io
import math
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from channel_dns import Reference, Sample
import channel_layers as channel


def reference():
    # The first slab straddles an interior knot. Local variances give
    # k = U/2 without adding the within-slab variation of mean speed.
    return Reference(
        (0, 0.125, 0.25, 1),
        tuple(
            Sample(u, u / 2, u / 4, u / 4, uv)
            for u, uv in (
                (0, 0),
                (2, -0.25),
                (2, -0.5),
                (4, 0),
            )
        ),
    )


def manufactured(mode="matched"):
    """Exact momentum balance on widths 1/4 and 3/4. SST is out of balance."""
    nu = channel.NU
    # Total viscosities 1 and 3 put resistance 1/8 + (3/8)/3 = 1/4
    # between centres. Interior stress is 3/4 of the wall stress.
    bulk = Reference.bulk_plus
    drive = bulk / (0.125 / nu + 0.75 * (3 / 16))
    u = 0.125 * drive / nu
    wall_omega = 800 * nu / 0.125**2
    return [
        channel.Layer(
            0,
            0,
            0.25,
            u,
            1,
            11,
            1 - nu,
            drive,
            -8 * nu,
            (wall_omega - 11) * 8 * nu,
            drive,
            bulk,
            7,
            mode,
        ),
        channel.Layer(
            1,
            0.25,
            1,
            u + drive * (3 / 16),
            2,
            8,
            3 - nu,
            drive * 0.75,
            -4,
            5,
            drive,
            bulk,
            7,
            mode,
        ),
    ]


class EquationTests(unittest.TestCase):
    def test_stationary_scalar_signs_and_convergence(self):
        # A numerical fixed point from voxel_sst_layers 4 2 matched.
        # Each record gives hi, u, k, omega, nu_t, shear, k_flux, omega_flux.
        state = [
            (
                0.1015363240915518,
                6.3123659241550545,
                0.16183892864659363,
                201.6280096518247,
                0.0005612706217082682,
                0.6828407017291318,
                -0.017506939384050887,
                162.58551744820775,
            ),
            (
                0.2689414213699951,
                13.632425048242064,
                1.9773421734591705,
                78.5233598476261,
                0.018123691397656117,
                0.6135075669145593,
                -0.15848618214369883,
                8.610490890841913,
            ),
            (
                0.5449457660765887,
                16.563538259275155,
                1.4911629222179101,
                25.659941236663332,
                0.05380583646227254,
                0.49919655278000646,
                0.07146432398880519,
                5.212662559053025,
            ),
            (
                1,
                18.011688808237803,
                0.9067356540063147,
                9.853143425386495,
                0.09202501322269624,
                0.31072955237876476,
                0.10157688723901347,
                1.7168993430663022,
            ),
        ]
        drive = 0.6828407017291318
        rows = [
            channel.Layer(
                i,
                state[i - 1][0] if i else 0,
                *q,
                drive,
                Reference.bulk_plus,
                136,
                "matched",
            )
            for i, q in enumerate(state)
        ]
        result = channel.analyse(rows, reference())
        for key, value in result.items():
            if key.endswith(("_residual", "_error_pa", "_budget_relative")):
                self.assertLess(value, 1e-10, key)
        # Reversing an interior flux breaks local balances while the
        # integrated balance sees only the wall flux and volume sources.
        rows[2] = rows[2]._replace(k_flux=-rows[2].k_flux)
        changed = channel.analyse(rows, reference())
        self.assertGreater(changed["k_residual"], 0.01)
        self.assertEqual(changed["k_flux_residual"], 2)
        self.assertEqual(changed["k_budget_relative"], result["k_budget_relative"])

    def test_geometric_weights_and_flux_orientation(self):
        rows = manufactured()
        self.assertEqual(
            channel.viscosity(rows, [r.nu_t for r in rows]), [channel.NU, 2]
        )
        gradient = channel.slopes(rows, "k", 0)
        self.assertEqual(gradient, [8, 2, 0])
        self.assertEqual(
            channel.scalar_flux(rows, gradient, [4, 8]), [-8 * channel.NU, -10]
        )
        # A signed source of 3 per metre balances F_low=-1, F_high=+2.
        self.assertEqual(channel.residual(-1, -2, 3), 0)
        self.assertEqual(channel.residual(-1, -2, 2), 0.2)

    def test_signed_wall_bias_and_weighted_rms(self):
        rows = manufactured()
        drive = rows[0].drive
        result = channel.analyse(rows, reference())
        self.assertAlmostEqual(result["wall_bias_pct"], 100 * (drive - 1))
        self.assertEqual(result["thickness_ratio"], 3)
        self.assertEqual(result["max_adjacent_ratio"], 3)
        self.assertAlmostEqual(result["first_y_plus"], Reference.re_tau / 8)
        self.assertAlmostEqual(
            result["first_y_plus_actual"], Reference.re_tau * math.sqrt(drive) / 8
        )
        for key in (
            "stress_error_pa",
            "viscosity_error_pa",
            "bulk_residual",
            "momentum_residual",
        ):
            self.assertLess(result[key], 1e-13)
        # The slab means for U are 1.5 and 3. Those for k are .75 and 1.5.
        for key, a, b, ref0, ref1 in (
            ("u", rows[0].u, rows[1].u, 1.5, 3),
            ("k", 1, 2, 0.75, 1.5),
        ):
            mse = 0.25 * (a - ref0) ** 2 + 0.75 * (b - ref1) ** 2
            self.assertAlmostEqual(result[key + "_rms"], math.sqrt(mse))
            self.assertAlmostEqual(
                result[key + "_relative_pct"],
                100 * math.sqrt(mse / (0.25 * ref0**2 + 0.75 * ref1**2)),
            )
        # The only nonzero shear error is on the interior dual interval of width 1/2.
        modeled = 0.75 * drive * (1 - channel.NU / 2)
        self.assertAlmostEqual(
            result["shear_rms_pa"], abs(modeled - 0.5) / math.sqrt(2)
        )
        self.assertAlmostEqual(result["shear_relative_pct"], 200 * abs(modeled - 0.5))

    def test_matched_energy_excludes_wall_and_gradient_includes_it(self):
        # Both cells are on the unbounded k/omega branch. A single
        # interior face with slope 2 contributes strain squared 2 per cell.
        rows = [r._replace(k=1, omega=20, nu_t=0.05) for r in manufactured()]
        du, zero = [4, 2, 0], [0, 0, 0]
        terms = channel.sources(rows, du, zero, zero)
        self.assertAlmostEqual(terms[0]["k_production"], 0.1)
        self.assertAlmostEqual(terms[1]["k_production"], 0.1)
        gradient = [r._replace(production="gradient") for r in rows]
        terms = channel.sources(gradient, du, zero, zero)
        self.assertAlmostEqual(terms[0]["k_production"], 0.45)
        self.assertAlmostEqual(terms[1]["k_production"], 0.05)

    def test_nonuniform_matched_production_equals_interior_turbulent_work(self):
        # Use only k and omega for the viscosity. The supplied nu_t values
        # intentionally disagree with the two reconstructed eddy viscosities.
        rows = [r._replace(omega=20) for r in manufactured()]
        terms = channel.sources(rows, [0, 2, 0], [0, 2, 0], [0, 0, 0])
        integrated = 0.25 * terms[0]["k_production"] + 0.75 * terms[1]["k_production"]
        nu = channel.NU
        harmonic = 1 / (0.25 / (nu + 0.05) + 0.75 / (nu + 0.1))
        self.assertAlmostEqual(integrated, 0.5 * (harmonic - nu) * 2**2)

    def test_matched_cap_limits_both_scalars(self):
        rows = [r._replace(k=1, omega=20, nu_t=0.05) for r in manufactured()]
        zero = [0, 0, 0]
        # Opposing face gradients cancel in the first cell viscosity
        # but leave enough shared work to hit 10 beta* k omega.
        terms = channel.sources(rows, [1000, -1000, 0], zero, zero)
        self.assertAlmostEqual(terms[0]["k_production"], 18)
        self.assertAlmostEqual(terms[0]["omega_production"], 200)

    def test_finite_balance_errors_remain_visible(self):
        rows = manufactured()
        rows[1] = rows[1]._replace(shear=rows[1].shear + 0.02)
        result = channel.analyse(rows, reference())
        self.assertAlmostEqual(result["stress_error_pa"], 0.02)
        self.assertAlmostEqual(result["viscosity_error_pa"], 0.02)
        for key in (
            "momentum_residual",
            "nu_t_residual",
            "k_flux_residual",
            "omega_flux_residual",
            "k_residual",
            "omega_residual",
            "k_budget_relative",
        ):
            self.assertGreater(result[key], 1e-4)


def nonnested():
    """The second fine cell straddles the target face at 1/4."""
    first = manufactured()[0]
    edges = (0, 0.125, 0.375, 0.5, 0.75, 1)
    return [
        first._replace(
            i=i, lo=lo, hi=edges[i + 1], u=2 * i + 1, k=2 ** (i + 1), drive=4, shear=5
        )
        for i, lo in enumerate(edges[:-1])
    ]


class FineGridTests(unittest.TestCase):
    def test_partial_cell_conservation_and_weighted_errors(self):
        a, b = manufactured()
        target = [
            a._replace(u=1, k=2, drive=2, shear=6),
            b._replace(u=7, k=16, drive=2),
        ]
        fine = nonnested()
        means, ratio = channel.remap(fine, target)
        self.assertEqual(means, [(2, 3), (20 / 3, 18)])
        self.assertEqual(ratio, 1)
        for i, name in enumerate(("u", "k")):
            self.assertAlmostEqual(
                sum(v.h * getattr(v, name) for v in fine),
                sum(c.h * m[i] for c, m in zip(target, means, strict=True)),
            )
        result = channel.compare_reference(target, fine)
        self.assertAlmostEqual(result["u_vs_reference_pct"], 100 / math.sqrt(103))
        self.assertAlmostEqual(result["k_vs_reference_pct"], 100 * math.sqrt(13 / 981))
        self.assertAlmostEqual(result["drive_bias_vs_reference_pct"], -50)
        self.assertAlmostEqual(result["wall_bias_vs_reference_pct"], 20)
        changed = [v._replace(omega=v.omega * 1e6) for v in fine]
        self.assertEqual(result, channel.compare_reference(target, changed))

    def test_reject_same_count_or_local_coarsening(self):
        target = manufactured()
        with self.assertRaisesRegex(ValueError, "more layers than the target"):
            channel.compare_reference(target, target)
        fine = nonnested()
        fine[0] = fine[0]._replace(hi=0.3)
        fine[1] = fine[1]._replace(lo=0.3)
        with self.assertRaisesRegex(ValueError, "locally coarser at i=0"):
            channel.compare_reference(target, fine)


class CsvTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.directory = Path(tmp.name)

    def write(self, rows, name="case.csv"):
        path = self.directory / name
        with path.open("w", newline="") as stream:
            writer = csv.writer(stream)
            writer.writerow(channel.Layer._fields)
            writer.writerows(rows)
        return path

    def test_one_summary_per_case(self):
        inputs = [
            str(self.write(manufactured(mode), mode + ".csv"))
            for mode in ("matched", "gradient")
        ]
        out = io.StringIO()
        with patch.object(channel.channel_dns, "load", return_value=reference()):
            with redirect_stdout(out):
                channel.main(["dns", *inputs])
        first, second = csv.DictReader(io.StringIO(out.getvalue()))
        self.assertEqual(first["file"], "matched.csv")
        self.assertNotIn("reference_file", first)
        self.assertEqual(second["production"], "gradient")
        self.assertNotEqual(first["k_residual"], second["k_residual"])

    def test_optional_reference_and_incompatible_requests(self):
        target = str(self.write(manufactured()))
        other = str(self.write(manufactured("gradient"), "other.csv"))
        fine = str(self.write(nonnested(), "fine.csv"))
        option = ["--reference", fine]
        out = io.StringIO()
        with patch.object(channel.channel_dns, "load", return_value=reference()):
            with redirect_stdout(out):
                channel.main(["dns", target, *option])
            (row,) = csv.DictReader(io.StringIO(out.getvalue()))
            self.assertEqual(row["reference_file"], "fine.csv")
            self.assertEqual(row["reference_n"], "5")
            for args, message in (
                ([target, other, *option], "same SST production"),
                ([target, *option, *option], "single fine-grid reference"),
            ):
                output, diagnostic = io.StringIO(), io.StringIO()
                with redirect_stdout(output), redirect_stderr(diagnostic):
                    with self.assertRaises(SystemExit) as error:
                        channel.main(["dns", *args])
                self.assertEqual(error.exception.code, 2)
                self.assertIn(message, diagnostic.getvalue())
                self.assertEqual(output.getvalue(), "")

    def test_invalid_geometries_and_states(self):
        first, last = manufactured()
        for rows, error in (
            ([], "Incomplete"),
            ([first], "Incomplete"),
            ([first, last._replace(hi=0.99)], "Incomplete"),
            ([first, last._replace(i=2)], "Invalid layer index"),
            ([first, last._replace(lo=0.251)], "Invalid layer index"),
            ([first, last._replace(omega=math.inf)], "Nonfinite data"),
            ([first, last._replace(k=-1)], "Nonphysical turbulent"),
            ([first, last._replace(drive=2)], "Invalid or inconsistent"),
            ([first, last._replace(production="gradient")], "Invalid or inconsistent"),
            ([first, last[:-1]], "Malformed layer"),
        ):
            with self.subTest(rows=rows), self.assertRaisesRegex(ValueError, error):
                channel.read(self.write(rows))


if __name__ == "__main__":
    unittest.main()
