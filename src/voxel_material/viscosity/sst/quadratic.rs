//! Pointwise Reynolds covariance diagnostics for incompressible mean flow.
//! See docs/implementation/voxel-quadratic-stress.md for conventions.
use super::SstError;

type Matrix = [[f64; 3]; 3];

/// Turbulent stress relation evaluated using a prescribed kinematic eddy viscosity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReynoldsLaw {
    /// Linear Boussinesq relation.
    Linear,
    /// Spalart's QCR2000 with Ccr1 = 0.3 and gradient normalization.
    Qcr2000,
}

/// Specific Reynolds stresses (velocity covariance, m²/s²) for diagnostics.
/// The deviator enters the mean momentum stress with the opposite sign.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReynoldsStress {
    /// Symmetric positive semidefinite covariance of trace 2k to roundoff.
    pub covariance: [[f64; 3]; 3],
    /// Unrestricted anisotropic covariance before realizability scaling.
    pub raw_deviator: [[f64; 3]; 3],
    /// Fraction of the raw deviator retained at constant kinetic energy.
    pub scale: f64,
    /// Transfer out of mean kinetic energy from the scaled deviator (m²/s³).
    /// No turbulence equation production cap or discrete face work is applied.
    pub production: f64,
}

fn norm(a: &Matrix) -> f64 {
    a.iter().flatten().copied().fold(0., f64::hypot)
}

// For a real symmetric 3x3 matrix scaled by its largest absolute entry.
// Jacobi rotations avoid cancellation of nearly repeated roots of a cubic.
// Bound any remaining off-diagonal terms using the Gershgorin intervals.
fn negative_minimum(mut a: Matrix) -> f64 {
    for _ in 0..8 {
        let mut done = true;
        for (p, q, r) in [(0, 1, 2), (0, 2, 1), (1, 2, 0)] {
            let b = a[p][q];
            if b.abs() <= f64::EPSILON {
                continue;
            }
            done = false;
            let d = 0.5 * (a[q][q] - a[p][p]);
            let t = b / (d + d.hypot(b).copysign(d));
            let c = 1. / t.hypot(1.);
            a[p][p] -= t * b;
            a[q][q] += t * b;
            a[p][q] = 0.;
            a[q][p] = 0.;
            let (x, y) = (a[p][r], a[q][r]);
            a[p][r] = c * (x - t * y);
            a[q][r] = c * (y + t * x);
            a[r][p] = a[p][r];
            a[r][q] = a[q][r];
        }
        if done {
            break;
        }
    }
    (0..3)
        .map(|i| -a[i][i] + a[i][(i + 1) % 3].abs() + a[i][(i + 2) % 3].abs())
        .fold(0., f64::max)
}

fn retained(d: Matrix, isotropic: f64) -> Result<f64, SstError> {
    let largest = d.iter().flatten().map(|v| v.abs()).fold(0., f64::max);
    // All eigenvalues have magnitude at most the maximum absolute row sum.
    if largest == 0. || largest <= isotropic / 3. {
        return Ok(1.);
    }
    if isotropic == 0. {
        return Ok(0.);
    }
    let bound = negative_minimum(d.map(|row| row.map(|v| v / largest)));
    if !(bound > 0. && bound.is_finite()) {
        return Err(SstError::NumericalRange);
    }
    let fraction = (isotropic / largest) / bound;
    if fraction == 0. {
        return Err(SstError::NumericalRange);
    }
    Ok(fraction.min(1.))
}

/// Evaluate a local stress on a prescribed mean velocity gradient G, where
/// G[i][j] = ∂uᵢ/∂xⱼ in 1/s. Supply k in m²/s² and νt in m²/s. The
/// trace of G is removed from the strain. The rotation tensor uses the
/// complete gradient. Results transform under constant orthogonal changes
/// of axes. Rotating frames require separate handling of system rotation.
///
/// Both laws scale the anisotropic part towards zero only if needed to
/// keep the covariance realizable. This extra constraint is separate from
/// the published constitutive relations. No solver field is changed.
///
/// # Errors
/// Rejects nonfinite inputs, negative k or νt and numerical range failures.
pub fn reynolds_stress(
    law: ReynoldsLaw,
    velocity_gradient: [[f64; 3]; 3],
    k: f64,
    nu_t: f64,
) -> Result<ReynoldsStress, SstError> {
    let g = velocity_gradient;
    if !g.iter().flatten().all(|v| v.is_finite()) {
        return Err(SstError::InvalidInput("velocity_gradient"));
    }
    for (name, value) in [("k", k), ("nu_t", nu_t)] {
        if value < 0. || !value.is_finite() {
            return Err(SstError::InvalidInput(name));
        }
    }
    let isotropic = (2. / 3.) * k;
    if k > 0. && isotropic < f64::MIN_POSITIVE {
        return Err(SstError::NumericalRange);
    }
    let mut e = [[0.; 3]; 3];
    let mut o = [[0.; 3]; 3];
    let magnitude = norm(&g);
    if !magnitude.is_finite() {
        return Err(SstError::NumericalRange);
    }
    for i in 0..3 {
        let (j, l) = ((i + 1) % 3, (i + 2) % 3);
        e[i][i] = (2. / 3.) * ((g[i][i] - g[j][j]) + (g[i][i] - g[l][l]));
        for j in 0..i {
            e[i][j] = g[i][j] + g[j][i];
            e[j][i] = e[i][j];
            if law == ReynoldsLaw::Qcr2000 && magnitude > 0. {
                o[i][j] = (g[i][j] - g[j][i]) / magnitude;
                o[j][i] = -o[i][j];
            }
        }
    }
    let mut raw = [[0.; 3]; 3];
    for i in 0..3 {
        for j in 0..=i {
            // OE + (OE)^T = OE - EO for antisymmetric O and symmetric E.
            let commutator: f64 = (0..3).map(|l| o[i][l] * e[j][l] + o[j][l] * e[i][l]).sum();
            let value = -nu_t * (e[i][j] - 0.3 * commutator);
            if !value.is_finite() {
                return Err(SstError::NumericalRange);
            }
            raw[i][j] = value;
            raw[j][i] = value;
        }
    }
    let scale = retained(raw, isotropic)?;
    let mut covariance = raw.map(|row| row.map(|v| v * scale));
    for (i, row) in covariance.iter_mut().enumerate() {
        row[i] += isotropic;
        if !row[i].is_finite() {
            return Err(SstError::NumericalRange);
        }
    }
    // The commutator does no work against symmetric strain.
    let rate = norm(&e);
    let production = (nu_t * rate) * scale * (0.5 * rate);
    if !production.is_finite() || (rate > 0. && nu_t > 0. && scale > 0. && production == 0.) {
        return Err(SstError::NumericalRange);
    }
    Ok(ReynoldsStress {
        covariance,
        raw_deviator: raw,
        scale,
        production,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_states_fail_before_any_zero_stress_shortcut() {
        for law in [ReynoldsLaw::Linear, ReynoldsLaw::Qcr2000] {
            let compute = |g, k, nu| reynolds_stress(law, g, k, nu);
            let zero = [[0.; 3]; 3];
            for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.] {
                assert_eq!(compute(zero, bad, 0.), Err(SstError::InvalidInput("k")));
                assert_eq!(compute(zero, 0., bad), Err(SstError::InvalidInput("nu_t")));
            }
            for i in 0..3 {
                for j in 0..3 {
                    let mut g = zero;
                    g[i][j] = f64::NAN;
                    assert_eq!(
                        compute(g, 0., 0.),
                        Err(SstError::InvalidInput("velocity_gradient"))
                    );
                }
            }
            for (g, k, nu) in [
                ([[f64::MAX; 3]; 3], 1., 1.),
                (zero, f64::from_bits(1), 0.),
                ([[0., 1e200, 0.], [0.; 3], [0.; 3]], 1e300, 1.),
                ([[0., 1e-200, 0.], [0.; 3], [0.; 3]], 1., 1.),
            ] {
                assert_eq!(compute(g, k, nu), Err(SstError::NumericalRange));
            }
        }
    }

    #[test]
    fn rotation_and_dilation_have_no_deviatoric_work() {
        for law in [ReynoldsLaw::Linear, ReynoldsLaw::Qcr2000] {
            for rate in [0., -8., 1e-6, 1e100] {
                let g = [
                    [rate, -2. * rate, 0.],
                    [2. * rate, rate, 0.],
                    [0., 0., rate],
                ];
                let stress = reynolds_stress(law, g, 3., 7.).unwrap();
                assert_eq!(stress.production, 0.);
                assert_eq!(stress.scale, 1.);
                assert_eq!(stress.raw_deviator, [[0.; 3]; 3]);
                assert_eq!(
                    stress.covariance,
                    [[2., 0., 0.], [0., 2., 0.], [0., 0., 2.]]
                );
            }
        }
    }

    #[test]
    fn zero_energy_binds_nonzero_deviator_and_eliminates_production() {
        let g = [[0., 1., 0.], [0.; 3], [0.; 3]];
        for law in [ReynoldsLaw::Linear, ReynoldsLaw::Qcr2000] {
            let zero = reynolds_stress(law, g, 0., 0.).unwrap();
            assert_eq!(zero.scale, 1.);
            assert_eq!(zero.production, 0.);
            let r = reynolds_stress(law, g, 0., 1.).unwrap();
            assert_eq!(r.scale, 0.);
            assert_eq!(r.production, 0.);
            assert_eq!(r.raw_deviator[0][1], -1.);
            assert_eq!(r.covariance, [[0.; 3]; 3]);
        }
    }
}
