//! Incompressible SST-2003m at a fluid point, with a separate smooth-wall
//! boundary value. See `docs/implementation/voxel-sst-law.md` for conventions.
//! This module neither advances the turbulence fields nor applies stresses.

mod quadratic;
pub use quadratic::{ReynoldsLaw, ReynoldsStress, reynolds_stress};

use std::fmt;

const A1: f64 = 0.31;
pub(in crate::voxel_material) const BETA_STAR: f64 = 0.09;
const BETA1: f64 = 0.075;
const SIGMA_OMEGA2: f64 = 0.856;

/// Local mean-flow and turbulence data in SI units for constant-density flow.
#[derive(Debug, Clone, Copy)]
pub struct SstPoint {
    /// Molecular kinematic viscosity ν (m²/s), positive.
    pub nu: f64,
    /// Density ρ (kg/m³), positive. Needed only for the dimensional CD floor.
    pub density: f64,
    /// Turbulent kinetic energy per unit mass (m²/s²), nonnegative.
    pub k: f64,
    /// Specific dissipation rate ω (1/s), positive.
    pub omega: f64,
    /// Distance to the nearest solid wall (m), positive.
    pub wall_distance: f64,
    /// Entry `[i][j]` is ∂uᵢ/∂xⱼ (1/s) for the incompressible mean velocity.
    pub velocity_gradient: [[f64; 3]; 3],
    /// Spatial gradient of k (m/s²).
    pub grad_k: [f64; 3],
    /// Spatial gradient of ω (1/(m s)).
    pub grad_omega: [f64; 3],
}

/// Specific source terms and total scalar diffusivities. Destruction terms
/// are nonnegative magnitudes. Multiply by ρ for the conservative density form.
#[derive(Debug, Clone, Copy)]
pub struct SstTerms {
    /// Inner weight for the coefficient blend.
    pub f1: f64,
    /// Weight on strain in the eddy viscosity limiter.
    pub f2: f64,
    /// Turbulent kinematic viscosity (m²/s), excluding molecular viscosity.
    pub nu_t: f64,
    /// Uncapped strain production, 2 νt S:S (m²/s³).
    pub strain_production: f64,
    /// Limited production of k (m²/s³).
    pub k_production: f64,
    /// Production of ω from the same limited production (1/s²).
    pub omega_production: f64,
    /// Dissipation of k (m²/s³).
    pub k_destruction: f64,
    /// Destruction of ω (1/s²).
    pub omega_destruction: f64,
    /// Signed cross-diffusion source in the ω equation (1/s²).
    pub cross_diffusion: f64,
    /// Coefficient multiplying ∇k inside the divergence (m²/s).
    pub k_diffusivity: f64,
    /// Coefficient multiplying ∇ω inside the divergence (m²/s).
    pub omega_diffusivity: f64,
}

impl SstTerms {
    /// Net k source (m²/s³), excluding transport and diffusion.
    pub fn k_source(&self) -> f64 {
        self.k_production - self.k_destruction
    }

    /// Net ω source (1/s²), including cross-diffusion exactly once.
    pub fn omega_source(&self) -> f64 {
        self.omega_production - self.omega_destruction + self.cross_diffusion
    }
}

/// Failure of a local SST calculation. No replacement value is supplied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SstError {
    /// A named field was nonfinite or outside its physical domain.
    InvalidInput(&'static str),
    /// The floating-point calculation exceeded its supported range.
    NumericalRange,
}

impl fmt::Display for SstError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(name) => write!(f, "invalid SST input {name}"),
            Self::NumericalRange => f.write_str("SST calculation exceeded floating-point range"),
        }
    }
}

impl std::error::Error for SstError {}

fn positive(name: &'static str, value: f64) -> Result<(), SstError> {
    if value.is_finite() && value > 0.0 {
        Ok(())
    } else {
        Err(SstError::InvalidInput(name))
    }
}

/// Return the smooth-wall Dirichlet value of ω (1/s), paired with k = 0.
/// `nu` is molecular viscosity (m²/s) and `first_distance` is the distance
/// in metres from the wall to the first solution point in the fluid.
///
/// # Errors
/// Rejects nonpositive or nonfinite arguments and unrepresentable results.
pub fn wall_omega(nu: f64, first_distance: f64) -> Result<f64, SstError> {
    positive("nu", nu)?;
    positive("first_distance", first_distance)?;
    let value = (nu / first_distance) * (60.0 / BETA1) / first_distance;
    if value.is_finite() && value > 0.0 {
        Ok(value)
    } else {
        Err(SstError::NumericalRange)
    }
}

/// Evaluate SST-2003m using strain-based production. The isotropic turbulent
/// stress is omitted from explicit momentum stresses. Use modified pressure
/// p + 2ρk/3 in a constant-density incompressible momentum equation.
///
/// The production cap applies to both equations. At k = 0, ω production
/// uses the continuous limit of limited k production divided by νt.
///
/// # Errors
/// Rejects invalid scalar inputs, nonfinite gradients and numerical range
/// failures. The caller supplies a gradient for incompressible flow and
/// owns the divergence check. The wall itself uses [`wall_omega`].
pub fn evaluate(point: &SstPoint) -> Result<SstTerms, SstError> {
    evaluate_source(point).map(|(terms, _, _)| terms)
}

// The strain-work discretization supplies a different squared strain
// for the two production terms. Freeze the limiter and viscosity at
// the same point as the coefficients in the momentum operator.
#[derive(Clone, Copy, Default)]
pub(in crate::voxel_material) struct Production {
    pub nu_t: f64,
    gamma: f64,
    limit: f64,
}

impl Production {
    pub fn rates(self, strain2: f64) -> [f64; 2] {
        let limited = strain2.min(self.limit);
        [self.nu_t * limited, self.gamma * limited]
    }
}

pub(in crate::voxel_material) fn evaluate_source(
    point: &SstPoint,
) -> Result<(SstTerms, Production, f64), SstError> {
    let SstPoint {
        nu,
        density,
        k,
        omega,
        wall_distance: d,
        velocity_gradient: g,
        grad_k,
        grad_omega,
    } = *point;
    positive("nu", nu)?;
    positive("density", density)?;
    positive("omega", omega)?;
    positive("wall_distance", d)?;
    if !k.is_finite() || k < 0.0 {
        return Err(SstError::InvalidInput("k"));
    }
    if !g.iter().flatten().all(|v| v.is_finite()) {
        return Err(SstError::InvalidInput("velocity_gradient"));
    }
    if !grad_k.into_iter().all(f64::is_finite) {
        return Err(SstError::InvalidInput("grad_k"));
    }
    if !grad_omega.into_iter().all(f64::is_finite) {
        return Err(SstError::InvalidInput("grad_omega"));
    }

    // The diagonal contributes 2 Gii² and each off-diagonal pair
    // contributes (Gij + Gji)² to 2 S:S.
    let mut strain2 = 0.0;
    let mut dot = 0.0;
    for i in 0..3 {
        strain2 += 2.0 * g[i][i].powi(2);
        for (j, row) in g[..i].iter().enumerate() {
            strain2 += (g[i][j] + row[i]).powi(2);
        }
        dot += grad_k[i] * grad_omega[i];
    }
    let cross = (2.0 * SIGMA_OMEGA2) * (dot / omega);
    // Divide the TMR CD expression by density, including its dimensional
    // lower bound. Only F1 uses this bound. The actual source retains sign.
    let cd = cross.max(1e-10 / density);
    let a = k.sqrt() / (BETA_STAR * omega) / d;
    let b = (500.0 * nu) / omega / d / d;
    let c = (4.0 * SIGMA_OMEGA2 * k) / cd / d / d;
    if ![strain2, cross, cd, a, b, c]
        .into_iter()
        .all(f64::is_finite)
    {
        return Err(SstError::NumericalRange);
    }
    let f1 = a.max(b).min(c).powi(4).tanh();
    let f2 = (2.0 * a).max(b).powi(2).tanh();
    let blend = |inner: f64, outer: f64| f1 * inner + (1.0 - f1) * outer;
    let gamma = blend(5.0 / 9.0, 0.44);
    let beta = blend(BETA1, 0.0828);

    // νt = k / rate. Cancel k before evaluating P_limited / νt so that
    // the zero-energy limit does not depend on an artificial k floor.
    let rate = omega.max(strain2.sqrt() * f2 / A1);
    let nu_t = k / rate;
    let production = Production {
        nu_t,
        gamma,
        limit: 10.0 * BETA_STAR * omega * rate,
    };
    let [k_production, omega_production] = production.rates(strain2);
    let terms = SstTerms {
        f1,
        f2,
        nu_t,
        strain_production: nu_t * strain2,
        k_production,
        omega_production,
        k_destruction: BETA_STAR * omega * k,
        omega_destruction: beta * omega * omega,
        cross_diffusion: (1.0 - f1) * cross,
        k_diffusivity: nu + blend(0.85, 1.0) * nu_t,
        omega_diffusivity: nu + blend(0.5, SIGMA_OMEGA2) * nu_t,
    };
    if !terms.strain_production.is_finite()
        || !terms.k_source().is_finite()
        || !terms.omega_source().is_finite()
        || !terms.k_diffusivity.is_finite()
        || !terms.omega_diffusivity.is_finite()
        || terms.omega_destruction == 0.0
        || (k > 0.0 && (nu_t == 0.0 || terms.k_destruction == 0.0))
    {
        return Err(SstError::NumericalRange);
    }
    Ok((terms, production, strain2))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHEAR: SstPoint = SstPoint {
        nu: 1e-5,
        density: 1.2,
        k: 2.0,
        omega: 10.0,
        wall_distance: 0.001,
        velocity_gradient: [[0., 2., 0.], [0.; 3], [0.; 3]],
        grad_k: [0.; 3],
        grad_omega: [0.; 3],
    };

    fn near(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() <= 2e-14 * expected.abs(),
            "{actual} vs {expected}"
        );
    }

    #[test]
    fn inner_shear_and_rigid_rotation() {
        // Only one velocity derivative. S² = 4, a₁ω = 3.1, so νt = k/ω.
        let shear = evaluate(&SHEAR).unwrap();
        assert_eq!((shear.f1, shear.f2), (1., 1.));
        near(shear.nu_t, 0.2);
        near(shear.k_diffusivity, 0.17001);
        near(shear.omega_diffusivity, 0.10001);
        near(shear.k_source(), 0.8 - 1.8);
        near(shear.omega_source(), 20. / 9. - 7.5);
        let spin = evaluate(&SstPoint {
            velocity_gradient: [[0., 8., 0.], [-8., 0., 0.], [0.; 3]],
            ..SHEAR
        })
        .unwrap();
        near(spin.nu_t, 0.2);
        assert_eq!((spin.k_production, spin.omega_production), (0., 0.));
    }

    #[test]
    fn pure_extension_limits_both_productions() {
        // S = 40 with zero vorticity. Uncapped k production is 24.8.
        let t = evaluate(&SstPoint {
            velocity_gradient: [[20., 0., 0.], [0., -20., 0.], [0.; 3]],
            ..SHEAR
        })
        .unwrap();
        near(t.nu_t, 0.0155);
        near(t.k_production, 18.);
        near(t.omega_production, 20_000. / 31.);
        near(t.k_source(), 16.2);
    }

    #[test]
    fn mixed_gradient_blends_coefficients_and_uses_signed_cross_diffusion() {
        // S² = 0.1, ∇k·∇ω = 0.0225. Independent decimal evaluation of the
        // dimensional equations with arguments 0.72 and 2 before the powers.
        let point = SstPoint {
            nu: 0.0001,
            k: 0.0081,
            omega: 1.,
            wall_distance: 1.,
            velocity_gradient: [[0.1, 0.3, 0.], [-0.2, -0.1, 0.1], [0.2, 0., 0.]],
            grad_k: [0.1, 0.1, 0.05],
            grad_omega: [0.2, -0.1, 0.25],
            ..SHEAR
        };
        let t = evaluate(&point).unwrap();
        near(t.f1, 0.2624506732560548);
        near(t.f2, 0.999329299739067);
        near(t.nu_t, 0.007945808460490575);
        near(t.k_production, 0.0007945808460490574);
        near(t.k_destruction, 0.000729);
        near(t.omega_production, 0.0470327633354033);
        near(t.omega_destruction, 0.08075288474860277);
        near(t.cross_diffusion, 0.028410400066176768);
        near(t.omega_source(), -0.005309721347022702);
        near(t.k_diffusivity, 0.007733001043487664);
        near(t.omega_diffusivity, 0.006159215772493023);

        let t = evaluate(&SstPoint {
            wall_distance: 2.,
            grad_omega: point.grad_omega.map(|v| -v),
            ..point
        })
        .unwrap();
        near(t.f1, 0.062418746747512514);
        near(t.cross_diffusion, -0.03852 * (1. - 0.062418746747512514));
    }

    #[test]
    fn viscous_length_sets_both_unsaturated_blends() {
        // 500ν/(ωd²) = 0.4 exceeds both 1/9 and 2/9.
        let t = evaluate(&SstPoint {
            nu: 0.0004,
            omega: 2.,
            k: 0.0001,
            wall_distance: 0.5,
            ..SHEAR
        })
        .unwrap();
        near(t.f1, 0.02559440906029339);
        near(t.f2, 0.1586485042974989);
    }

    #[test]
    fn dimensional_cd_floor_only_enters_the_first_blend() {
        for (density, f1) in [(1., 0.013743826901846234), (2., 0.2164371190752761)] {
            // At zero gradient, the CD argument reduces to 0.3424 times ρ.
            let t = evaluate(&SstPoint {
                density,
                nu: 0.004,
                k: 1e-11,
                omega: 1.,
                wall_distance: 1.,
                ..SHEAR
            })
            .unwrap();
            near(t.f1, f1);
            near(t.f2, 4_f64.tanh());
            assert_eq!(t.cross_diffusion, 0.);
        }
    }

    #[test]
    fn zero_energy_limit_and_wall_data_are_distinct() {
        let t = evaluate(&SstPoint { k: 0., ..SHEAR }).unwrap();
        assert_eq!((t.f1, t.nu_t, t.k_source()), (0., 0., 0.));
        assert_eq!((t.k_diffusivity, t.omega_diffusivity), (1e-5, 1e-5));
        near(t.omega_production, 1.76);
        near(t.omega_source(), 1.76 - 8.28);
        for k in [0., 1e-24] {
            let capped = evaluate(&SstPoint {
                k,
                velocity_gradient: [[0., 40., 0.], [0.; 3], [0.; 3]],
                ..SHEAR
            })
            .unwrap();
            near(capped.omega_production, 15_840. / 31.);
        }
        near(wall_omega(1e-5, 0.001).unwrap(), 8000.);
        near(wall_omega(1e-5, 0.0005).unwrap(), 32000.);
    }

    #[test]
    fn invalid_and_unrepresentable_data_are_errors_even_at_zero_energy() {
        let rest = SstPoint { k: 0., ..SHEAR };
        for bad in [0., -1., f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(wall_omega(bad, 1.).is_err());
            assert!(wall_omega(1., bad).is_err());
            for p in [
                SstPoint {
                    density: bad,
                    ..rest
                },
                SstPoint { nu: bad, ..rest },
                SstPoint { omega: bad, ..rest },
                SstPoint {
                    wall_distance: bad,
                    ..rest
                },
            ] {
                assert!(matches!(evaluate(&p), Err(SstError::InvalidInput(_))));
            }
            if bad != 0. {
                assert!(evaluate(&SstPoint { k: bad, ..rest }).is_err());
            }
            if !bad.is_finite() {
                let mut p = rest;
                p.velocity_gradient[2][1] = bad;
                assert!(evaluate(&p).is_err());
                assert!(
                    evaluate(&SstPoint {
                        grad_k: [0., bad, 0.],
                        ..rest
                    })
                    .is_err()
                );
                assert!(
                    evaluate(&SstPoint {
                        grad_omega: [bad, 0., 0.],
                        ..rest
                    })
                    .is_err()
                );
            }
        }
        assert_eq!(wall_omega(1., 1e-200), Err(SstError::NumericalRange));
        assert_eq!(
            evaluate(&SstPoint {
                omega: f64::MAX,
                ..SHEAR
            })
            .unwrap_err(),
            SstError::NumericalRange
        );
    }
}
