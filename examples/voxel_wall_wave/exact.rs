//! Unit-amplitude velocity and pressure for the periodic wall channel.
use std::f64::consts::PI;

const A: f64 = 0.08;
const K: f64 = 4. * PI;
const L: f64 = 1.5 * K;
const B: f64 = 0.75;
const MU: f64 = 0.002;
const TANGENT: [f64; 3] = [0., 1., 0.5];

fn phase([_, y, z]: [f64; 3]) -> f64 {
    // Make both copies of a periodic MAC face agree exactly.
    K * (y.rem_euclid(0.5) + z.rem_euclid(0.5))
}

// Averaging a Fourier mode of wavenumber k over one interval of width h
// multiplies each sine or cosine by sinc(k h / 2).
fn filter(k: f64, h: f64) -> f64 {
    let a = 0.5 * k * h;
    a.sin() / a
}

pub(super) fn pressure(x: [f64; 3]) -> f64 {
    x[0] * (0.1 + 0.03 * phase(x).cos())
}

/// Wall shear on the solid, averaged across the width perpendicular to
/// tangential component d. Both walls have F″ = 2 and zero normal speed.
pub(super) fn shear(d: usize, x: [f64; 3], h: f64, high: bool) -> f64 {
    let inward = if high { -1. } else { 1. };
    -inward * MU * A * TANGENT[d] * 2. * (B + filter(K, h) * phase(x).sin())
}

/// Face means of velocity, Laplacian, convective derivative and pressure
/// gradient for component d, before applying time factors or material data.
pub(super) fn sample(d: usize, x: [f64; 3], h: f64) -> [f64; 4] {
    let (sin, cos) = phase(x).sin_cos();
    let w = filter(K, h);
    let q = x[0] * (1. - x[0]);
    let f = q * q;
    let df = 2. * q * (1. - 2. * x[0]);
    let ddf = 2. - 12. * q;
    if d == 0 {
        // Here X is fixed. In the convective term cos² + S sin
        // reduces to 1 + B sin before averaging over Y and Z.
        let c = w * w * cos;
        return [
            A * L * f * c,
            A * L * (ddf - 2. * K * K * f) * c,
            (A * L).powi(2) * f * df * (1. + B * w * w * sin),
            0.1 + 0.03 * c,
        ];
    }

    // On a tangential face average over X and one periodic coordinate.
    // The X polynomials are F′, F‴ and F′² − F F″ = 2 q² (1 − 2 q).
    // Integrate their even terms about the face centre using <s^2j>.
    let m2 = h * h / 12.;
    let m4 = h.powi(4) / 80.;
    let m6 = h.powi(6) / 448.;
    let dddf = 12. * (2. * x[0] - 1.);
    let slope = df + 0.5 * m2 * dddf;
    let transport =
        2. * (f * (1. - 2. * q) + m2 * (1. - 12. * q + 30. * f) + m4 * (7. - 30. * q) + 2. * m6);
    let s = B + w * sin;
    // Mean of S cos includes the second harmonic of the mixed mode.
    let sc = B * w * cos + filter(2. * K, h) * sin * cos;
    let a = A * TANGENT[d];
    [
        -a * slope * s,
        -a * (dddf * s - 2. * K * K * slope * w * sin),
        a * A * L * transport * sc,
        -0.03 * K * x[0] * w * sin,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    // Use the point field as given, without the moment or harmonic identities.
    fn field([x, y, z]: [f64; 3]) -> [f64; 4] {
        let phi = 4. * PI * (y + z);
        let f = x.powi(2) * (1. - x).powi(2);
        let df = 2. * x - 6. * x.powi(2) + 4. * x.powi(3);
        [
            0.08 * 6. * PI * f * phi.cos(),
            -0.08 * df * (phi.sin() + 0.75),
            -0.04 * df * (phi.sin() + 0.75),
            0.1 * x + 0.03 * x * phi.cos(),
        ]
    }

    fn offset(mut x: [f64; 3], axis: usize, delta: f64) -> [f64; 3] {
        x[axis] += delta;
        x
    }

    // Five-point differences of the smooth extension through the walls.
    fn point_derivatives(d: usize, x: [f64; 3]) -> [f64; 4] {
        let u = field(x);
        let mut result = [u[d], 0., 0., 0.];
        let step = 0.0005;
        for axis in 0..3 {
            let [a, b, c, e] = [-2., -1., 1., 2.].map(|i| field(offset(x, axis, step * i)));
            let first = |j: usize| (a[j] - 8. * b[j] + 8. * c[j] - e[j]) / (12. * step);
            result[1] +=
                (-a[d] + 16. * b[d] - 30. * u[d] + 16. * c[d] - e[d]) / (12. * step * step);
            result[2] += u[axis] * first(d);
            if axis == d {
                result[3] = first(3);
            }
        }
        result
    }

    // Gauss-Legendre on [-1, 1], normalized to give the mean.
    fn nodes() -> impl Iterator<Item = (f64, f64)> {
        [
            (0.1834346424956498, 0.362683783378362),
            (0.525532409916329, 0.3137066458778873),
            (0.7966664774136267, 0.2223810344533745),
            (0.9602898564975363, 0.1012285362903763),
        ]
        .into_iter()
        .flat_map(|(s, w)| [(-s, w / 2.), (s, w / 2.)])
    }

    #[test]
    fn face_means_match_quadrature_of_differentiated_point_fields() {
        for h in [1. / 8., 1. / 36., 1. / 128.] {
            for x in [
                [0.5 * h, 0., 0.25],
                [0.34, 0.16, 0.29],
                [1. - 0.5 * h, 0.41, 0.5],
            ] {
                assert!((pressure(x) - field(x)[3]).abs() < 1e-16);
                for d in 0..3 {
                    let mut reference = [0.; 4];
                    for (s, w) in nodes() {
                        let y = offset(x, (d + 1) % 3, s * h * 0.5);
                        for (t, v) in nodes() {
                            let z = offset(y, (d + 2) % 3, t * h * 0.5);
                            let values = point_derivatives(d, z);
                            for j in 0..4 {
                                reference[j] += w * v * values[j];
                            }
                        }
                    }
                    let actual = sample(d, x, h);
                    for (i, tol) in [2e-15, 1e-8, 1e-12, 3e-11].into_iter().enumerate() {
                        assert!(
                            (actual[i] - reference[i]).abs() < tol,
                            "d={d} x={x:?} h={h} calculated {actual:?}, expected {reference:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn signed_wall_shear_matches_line_integrals_of_inward_slopes() {
        for high in [false, true] {
            for d in [1, 2] {
                let x = [if high { 1. } else { 0. }, 0.41, 0.074];
                let h = 1. / 16.;
                let mut reference = 0.;
                for (s, w) in nodes() {
                    let p = offset(x, 3 - d, 0.5 * h * s);
                    assert_eq!(&field(p)[..3], &[0.; 3]);
                    // A one-sided cubic derivative is exact in X here.
                    let step = 0.125;
                    let [a, b, c] = [1., 2., 3.].map(|i| {
                        let dx = if high { -i * step } else { i * step };
                        field(offset(p, 0, dx))[d]
                    });
                    reference += w * 0.002 * (18. * a - 9. * b + 2. * c) / (6. * step);
                }
                assert!((shear(d, x, h, high) - reference).abs() < 1e-17);
            }
        }
    }

    #[test]
    fn mac_fluxes_close_throughout_the_domain_and_match_at_seams() {
        let h = 1. / 16.;
        for i in 0..16 {
            for j in 0..8 {
                for k in 0..8 {
                    let x = [i, j, k].map(|q| (q as f64 + 0.5) * h);
                    let mut divergence = 0.;
                    for d in 0..3 {
                        let lo = offset(x, d, -0.5 * h);
                        let hi = offset(x, d, 0.5 * h);
                        let left = sample(d, lo, h);
                        let right = sample(d, hi, h);
                        if d != 0 && lo[d] == 0. {
                            assert_eq!(left, sample(d, offset(lo, d, 0.5), h));
                        }
                        if d == 0 && i == 0 {
                            assert_eq!(left[0], 0.);
                        }
                        if d == 0 && i == 15 {
                            assert_eq!(right[0], 0.);
                        }
                        divergence += (right[0] - left[0]) / h;
                    }
                    assert!(divergence.abs() < 1e-14, "{x:?}: {divergence}");
                }
            }
        }
    }
}
