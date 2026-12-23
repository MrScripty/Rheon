"""Small positive and adverse cases for the isolated experiment."""

import unittest

import numpy as np

from grid import Fixture
from multigrid import prolong, restrict
from run import CASES, run
import gauge
import interface
import tensor_train
import transform


class PressureTests(unittest.TestCase):
    def test_each_default_case_recovers_pressure_and_curl_velocity(self):
        for method, case in CASES.items():
            with self.subTest(method=method):
                result = run(method, Fixture(8, case))
                self.assertLess(result["pressure_error_pa"], 1e-7)
                self.assertLess(result["velocity_error_m_s"], 1e-8)
                self.assertLess(result["divergence_s_inv"], 1e-8)

    def test_grid_check_accepts_constant_gauge_and_refuses_missing_correction(self):
        case = Fixture(8, "sphere")
        case.verify(case.pressure + 4)
        with self.assertRaisesRegex(ValueError, "3D projection checks failed"):
            case.verify(np.zeros_like(case.rhs))

    def test_restriction_is_adjoint_and_interpolation_preserves_constants(self):
        rng = np.random.default_rng(19)
        coarse = rng.normal(size=(4, 4, 4))
        fine = rng.normal(size=(8, 8, 8))
        self.assertAlmostEqual(
            np.vdot(prolong(coarse), fine), np.vdot(coarse, restrict(fine))
        )
        np.testing.assert_array_equal(prolong(np.ones_like(coarse)), np.ones_like(fine))

    def test_transform_requires_layered_density(self):
        with self.assertRaisesRegex(ValueError, "horizontally uniform density"):
            transform.solve(Fixture(16, "sphere"))

    def test_interface_recovers_all_cells_and_gauge_across_density_profiles(self):
        for case in ("uniform", "layers", "sphere", "bubble", "diffuse"):
            with self.subTest(case=case):
                fixture = Fixture(16, case)
                pressure, details = interface.solve(fixture)
                fixture.verify(pressure)
                self.assertEqual(pressure[0, 0, 0], 0.0)
                changes = sum(
                    np.count_nonzero(np.diff(fixture.density, axis=d)) for d in range(3)
                )
                self.assertEqual(details["jump_faces"], changes)
                if case == "uniform":
                    self.assertEqual(details["poisson_solves"], 1)

    def test_interface_refuses_incompatible_source_before_removing_constant_mode(self):
        case = Fixture(8, "sphere")
        case.rhs[0, 0, 0] += 1.0
        with self.assertRaisesRegex(ValueError, "incompatible sealed-box RHS"):
            interface.solve(case)

    def test_interface_refuses_nonpositive_density(self):
        case = Fixture(8, "sphere")
        case.density[0, 0, 0] = 0.0
        with self.assertRaisesRegex(ValueError, "positive finite cell densities"):
            interface.solve(case)

    def test_both_pressure_references_balance_gravity_in_flat_layers(self):
        result = gauge.compare(16, "layers")
        for representation in ("separate_reference", "shifted_voxels"):
            self.assertLess(result[representation]["speed_max_m_s"], 1e-10)
            self.assertLess(result[representation]["relative_residual"], 1e-11)

    def test_qtt_requires_unit_density(self):
        with self.assertRaisesRegex(ValueError, "unit density"):
            tensor_train.solve(Fixture(8, "layers"))

    def test_qtt_rejects_broadband_rhs_outside_rank_budget(self):
        case = Fixture(16, "uniform")
        case.rhs = np.random.default_rng(23).normal(size=case.rhs.shape)
        case.rhs -= case.rhs.mean()
        with self.assertRaisesRegex(ValueError, "rank budget cannot represent"):
            tensor_train.solve(case)


if __name__ == "__main__":
    unittest.main()
