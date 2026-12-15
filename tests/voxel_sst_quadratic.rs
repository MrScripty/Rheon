//! Independent pointwise stress checks. The manufactured cases below use
//! row and column Gram matrices for QCR2000 and principal minors for the
//! realizability boundary. No solver tensor or eigenvalue helpers are used.

use rheon::voxel_material::sst::{
    ReynoldsLaw::{self, Linear, Qcr2000},
    SstError, reynolds_stress,
};
use std::array::from_fn;

type Matrix = [[f64; 3]; 3];

fn tensor(f: impl Fn(usize, usize) -> f64) -> Matrix {
    from_fn(|i| from_fn(|j| f(i, j)))
}

fn near(value: f64, expected: f64, unit: f64) {
    let allowance = 2e-12 * unit;
    assert!(
        (value - expected).abs() <= allowance,
        "{value:e} vs {expected:e}, allowed error {allowance:e}"
    );
}

fn near_tensor(value: Matrix, expected: Matrix, unit: f64) {
    for (a, b) in value
        .into_iter()
        .flatten()
        .zip(expected.into_iter().flatten())
    {
        near(a, b, unit);
    }
}

fn trace(a: Matrix) -> f64 {
    a[0][0] + a[1][1] + a[2][2]
}

fn contract(a: Matrix, b: Matrix) -> f64 {
    a.into_iter()
        .flatten()
        .zip(b.into_iter().flatten())
        .map(|(x, y)| x * y)
        .sum()
}

fn multiple(a: Matrix, factor: f64) -> Matrix {
    tensor(|i, j| a[i][j] * factor)
}

#[test]
fn simple_shear_reversal_preserves_the_qcr_normal_split() -> Result<(), SstError> {
    // For du/dy = g the XY block has eigenvalues ±nu_t |g| hypot(1,c).
    // The third principal value is zero before the isotropic part is added.
    for g in [-4.0_f64, 4.0] {
        let gradient = [[0., g, 0.], [0.; 3], [0.; 3]];
        for (law, c) in [(Linear, 0.), (Qcr2000, 0.6)] {
            let shear = -0.5 * g;
            let normal = c * shear.abs();
            let d = [[normal, shear, 0.], [shear, -normal, 0.], [0.; 3]];
            for k in [0.375, 3.0, 6.0] {
                let r = reynolds_stress(law, gradient, k, 0.5)?;
                let b = 2. * k / 3.;
                let limit = (b / shear.hypot(normal)).min(1.);
                near_tensor(r.raw_deviator, d, shear.abs());
                near(r.scale, limit, limit);
                near_tensor(
                    r.covariance,
                    [
                        [b + limit * normal, limit * shear, 0.],
                        [limit * shear, b - limit * normal, 0.],
                        [0., 0., b],
                    ],
                    k,
                );
                near(r.production, -limit * shear * g, limit * g * g);
            }
        }
    }
    Ok(())
}

fn rotate(a: Matrix, frame: Matrix) -> Matrix {
    // Evaluate each bilinear form directly in the new frame.
    tensor(|i, j| {
        (0..3)
            .map(|m| {
                (0..3)
                    .map(|n| frame[i][m] * a[m][n] * frame[j][n])
                    .sum::<f64>()
            })
            .sum()
    })
}

// Unit quaternion (1,2,3,4)/sqrt(30). Every entry mixes coordinate axes.
const ROTATION: Matrix = [
    [-20. / 30., 4. / 30., 22. / 30.],
    [20. / 30., -10. / 30., 20. / 30.],
    [10. / 30., 28. / 30., 4. / 30.],
];

#[test]
fn repeated_minimum_limits_to_a_rank_one_covariance() -> Result<(), SstError> {
    // Removing the dilatation gives E = diag(4,4,-8). At scale 1/2 two
    // eigenvalues vanish together. The isotropic pressure does no deviatoric work.
    let g = [[5., 0., 0.], [0., 5., 0.], [0., 0., -1.]];
    let principal = [[0.; 3], [0.; 3], [0., 0., 3.]];
    for law in [Linear, Qcr2000] {
        let r = reynolds_stress(law, rotate(g, ROTATION), 1.5, 0.5)?;
        near(r.scale, 0.5, 0.5);
        near_tensor(r.covariance, rotate(principal, ROTATION), 3.);
        near(r.production, 12., 12.);
    }
    Ok(())
}

const GENERAL: Matrix = [[-1.25, 1., 2.75], [0.25, 0.125, -3.5], [1.25, 0.75, 1.625]];

#[test]
fn covariance_and_work_transform_under_rotations_and_reflections() -> Result<(), SstError> {
    let mut reflected = ROTATION;
    reflected[2] = reflected[2].map(|x| -x);
    for law in [Linear, Qcr2000] {
        for k in [0.1, 8.] {
            let base = reynolds_stress(law, GENERAL, k, 0.2)?;
            assert_eq!(base.scale < 1., k < 1.);
            for frame in [ROTATION, reflected] {
                let result = reynolds_stress(law, rotate(GENERAL, frame), k, 0.2)?;
                near_tensor(result.raw_deviator, rotate(base.raw_deviator, frame), 1.);
                near_tensor(result.covariance, rotate(base.covariance, frame), k);
                near(result.scale, base.scale, base.scale);
                near(result.production, base.production, base.production);
            }
        }
    }
    Ok(())
}

#[test]
fn positive_unit_rescaling_preserves_the_retained_fraction() -> Result<(), SstError> {
    // G scales by a, nu_t by b and k by ab. Stresses have the units of k,
    // while power per mass carries an additional inverse time.
    for law in [Linear, Qcr2000] {
        for k in [0.1, 8.] {
            let base = reynolds_stress(law, GENERAL, k, 0.2)?;
            for (p, q) in [(-180, 80), (180, -80), (-80, 80), (0, 100)] {
                let (a, b) = (2.0_f64.powi(p), 2.0_f64.powi(q));
                let r = reynolds_stress(law, multiple(GENERAL, a), k * a * b, 0.2 * b)?;
                near(r.scale, base.scale, base.scale);
                near_tensor(r.raw_deviator, multiple(base.raw_deviator, a * b), a * b);
                near_tensor(r.covariance, multiple(base.covariance, a * b), k * a * b);
                let expected = base.production * a * a * b;
                near(r.production, expected, expected);
            }
        }
    }
    Ok(())
}

fn gram_reference(g: Matrix, law: ReynoldsLaw, nu_t: f64) -> Matrix {
    // Expand the normalized rotation commutator algebraically:
    // OE - EO = 2 (G G^T - G^T G) / ||G||. This also makes the effect of
    // the full gradient norm observable on nonzero-trace inputs.
    let coefficient = match law {
        Linear => 0.,
        Qcr2000 => 0.6 / contract(g, g).sqrt(),
    };
    tensor(|i, j| {
        let rows: f64 = (0..3).map(|k| g[i][k] * g[j][k]).sum();
        let columns: f64 = (0..3).map(|k| g[k][i] * g[k][j]).sum();
        let isotropic = if i == j { 2. * trace(g) / 3. } else { 0. };
        nu_t * (isotropic - g[i][j] - g[j][i] + coefficient * (rows - columns))
    })
}

fn determinant([[a, b, c], [d, e, f], [g, h, i]]: Matrix) -> f64 {
    a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g)
}

fn covariance(d: Matrix, b: f64, scale: f64) -> Matrix {
    tensor(|i, j| scale * d[i][j] + if i == j { b } else { 0. })
}

fn limiting_fraction(d: Matrix, b: f64) -> f64 {
    // Along bI + tD all eigenvalues are affine in t. Bisect from the
    // strictly positive side using Sylvester's leading-minor criterion.
    let (mut lo, mut hi) = (0., 1.);
    for _ in 0..64 {
        let t = (lo + hi) * 0.5;
        let a = covariance(d, b, t);
        if a[0][0] > 0. && a[0][0] * a[1][1] > a[0][1] * a[1][0] && determinant(a) > 0. {
            lo = t;
        } else {
            hi = t;
        }
    }
    lo
}

fn check_psd(c: Matrix, k: f64) {
    let a = multiple(c, 1. / k);
    near(trace(a), 2., 2.);
    for i in 0..3 {
        assert!(a[i][i] >= -2e-12);
        for j in 0..i {
            near(a[i][j], a[j][i], 1.);
            assert!(a[i][i] * a[j][j] - a[i][j] * a[j][i] >= -2e-12);
        }
    }
    assert!(determinant(a) >= -2e-12);
}

#[test]
fn manufactured_gradients_match_independent_gram_minors_and_work() -> Result<(), SstError> {
    // Reproducible, bounded, non-symmetric gradients with all nine entries
    // independent of the stress calculation. Both sides of the limiter are tested.
    let mut seed = 0xc394_8bd5_8fa3_12f7_u64;
    let mut draw = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        f64::from((seed >> 32) as u32) / f64::from(u32::MAX)
    };
    for _ in 0..256 {
        let g = from_fn(|_| from_fn(|_| 6. * draw() - 3.));
        let nu_t = 0.1 + 0.4 * draw();
        for law in [Linear, Qcr2000] {
            let raw = gram_reference(g, law, nu_t);
            let unit = nu_t * contract(g, g).sqrt();
            for k in [0.0001, 1., 32.] {
                let r = reynolds_stress(law, g, k, nu_t)?;
                let b = 2. * k / 3.;
                let t = limiting_fraction(raw, b);
                near_tensor(r.raw_deviator, raw, unit);
                near(trace(r.raw_deviator), 0., unit);
                assert!(0. < r.scale && r.scale <= 1.);
                near(r.scale, t, t);
                near_tensor(r.covariance, covariance(raw, b, t), k);
                check_psd(r.covariance, k);

                // Reconstruct the dissipative transfer directly from C:G
                // after removing pressure work, including for nonzero div u.
                let work = b * trace(g) - contract(r.covariance, g);
                assert!(r.production >= 0.);
                near(r.production, work, t * nu_t * contract(g, g));
            }
        }
    }
    Ok(())
}
