//! Wall-adapting local eddy viscosity, Nicoud & Ducros (1999), eqs. 10 and 13.

/// Kinematic eddy viscosity in m²/s. `gradient[i][j]` is ∂uᵢ/∂xⱼ in s⁻¹,
/// `width` is the filter length in metres and `cw` is dimensionless.
/// Callers must reject nonfinite results, including invalid inputs.
pub(super) fn kinematic(gradient: [[f64; 3]; 3], width: f64, cw: f64) -> f64 {
    if !width.is_finite() || width <= 0.0 || !cw.is_finite() || cw < 0.0 {
        return f64::NAN;
    }
    let mut scale = 0.0_f64;
    for x in gradient.iter().flatten() {
        if !x.is_finite() {
            return f64::NAN;
        }
        scale = scale.max(x.abs());
    }
    if scale == 0.0 || cw == 0.0 {
        return 0.0;
    }

    // The quotient is homogeneous of degree one in G. Normalizing before
    // forming G² avoids sixth powers of the dimensional gradient.
    let g = gradient.map(|row| row.map(|x| x / scale));
    let square: [[f64; 3]; 3] = std::array::from_fn(|i| {
        std::array::from_fn(|j| g[i][0] * g[0][j] + g[i][1] * g[1][j] + g[i][2] * g[2][j])
    });
    let mean = (square[0][0] + square[1][1] + square[2][2]) / 3.0;
    let deviator =
        |i: usize, j: usize| 0.5 * (square[i][j] + square[j][i]) - if i == j { mean } else { 0.0 };
    let mut strain2 = 0.0;
    let mut deviator2 = 0.0;
    for (i, row) in g.iter().enumerate() {
        for (j, &derivative) in row.iter().enumerate() {
            let s = 0.5 * (derivative + g[j][i]);
            let d = deviator(i, j);
            strain2 += s * s;
            deviator2 += d * d;
        }
    }
    // A near-shear gradient can have a representable response even if
    // the normalized squared norm rounds to zero. Recover the norm there.
    let mut norm = deviator2.sqrt();
    if deviator2 < f64::MIN_POSITIVE {
        norm = 0.0;
        for i in 0..3 {
            for j in 0..3 {
                let d = deviator(i, j);
                if d != 0.0 {
                    norm = norm.hypot(d);
                }
            }
        }
    }
    if norm == 0.0 {
        return 0.0;
    }
    let denominator = strain2 * strain2 * strain2.sqrt() + deviator2 * norm.sqrt();
    // Evaluate the square root first. A small width can compensate a
    // large gradient and conversely. Dividing before cubing also retains
    // near-shear responses whose normalized numerator would underflow.
    let root = (cw * width) * (scale.sqrt() * norm) * (norm / denominator).sqrt();
    root * root
}

#[cfg(test)]
mod tests {
    use super::kinematic;

    const MIXED: [[f64; 3]; 3] = [[1., 3., 0.], [-2., -1., 1.], [2., 0., 0.]];

    fn near(actual: f64, expected: f64) {
        assert!(
            (actual / expected - 1.).abs() < 2e-14,
            "{actual} vs {expected}"
        );
    }

    #[test]
    fn rest_simple_shear_and_disabled_model_have_no_eddy_viscosity() {
        let mut g = [[0.; 3]; 3];
        assert_eq!(kinematic(g, 1., 0.5), 0.);
        g[0][1] = 7.;
        g[2][1] = -3.;
        assert_eq!(kinematic(g, 1., 0.5), 0.);
        assert_eq!(kinematic(MIXED, 1., 0.), 0.);
    }

    #[test]
    fn rotation_has_finite_viscosity_even_with_zero_strain() {
        let g = [[0., -5., 0.], [5., 0., 0.], [0.; 3]];
        // D is diagonal with entries (-1, -1, 2) ω²/3.
        near(kinematic(g, 0.2, 0.5), 0.05 * (2_f64 / 3.).powf(0.25));
    }

    #[test]
    fn mixed_flow_has_known_contractions_and_scaling() {
        // G² rows are (-5,0,3), (2,-5,-1), (2,6,0). S:S = 5, D:D = 131/3.
        let d2 = 131_f64 / 3.;
        let frequency = d2.powf(1.5) / (5_f64.powf(2.5) + d2.powf(1.25));
        near(kinematic(MIXED, 0.4, 0.5), 0.04 * frequency);
        for rate in [1e-280_f64, -1., 1e280] {
            let gradient = MIXED.map(|row| row.map(|x| rate * x));
            near(kinematic(gradient, 1., 1.), rate.abs() * frequency);
            near(kinematic(gradient, 1. / rate.abs().sqrt(), 1.), frequency);
        }
    }

    #[test]
    fn extreme_width_can_offset_the_frequency() {
        for rate in [1e-300_f64, 1e300] {
            let g = [[0., -rate, 0.], [rate, 0., 0.], [0.; 3]];
            near(kinematic(g, 1. / rate, 1.), (2_f64 / 3.).powf(0.25) / rate);
        }
    }

    #[test]
    fn a_rotated_gradient_gives_the_same_scalar() {
        // Q G Qᵀ for a rotation about Z with cosine 3/5 and sine 4/5.
        let rotated =
            [[-19., 83., -20.], [-42., 19., 15.], [30., 40., 0.]].map(|row| row.map(|x| x / 25.));
        near(kinematic(rotated, 0.03, 0.5), kinematic(MIXED, 0.03, 0.5));
    }

    #[test]
    fn cubic_wall_limit_for_a_divergence_free_no_slip_field() {
        // u=(y,0,xy) at x=0. S:S=(1+y²)/2, D:D=y²/2, so νt/y³→2
        // when Cw Δ = 1. This also exercises the off-diagonal entries.
        for y in [1e-8_f64, 1e-20, 1e-80] {
            let g = [[0., 1., 0.], [0.; 3], [y, 0., 0.]];
            near(kinematic(g, 2., 0.5), 2. * y.powi(3));
        }
        // The same field with y=10⁻²⁰⁰ and all rates scaled by 10³⁰⁰.
        let g = [[0., 1e300, 0.], [0.; 3], [1e100, 0., 0.]];
        near(kinematic(g, 2., 0.5), 2e-300);
    }

    #[test]
    fn invalid_data_is_visible_even_when_the_model_would_vanish() {
        let rest = [[0.; 3]; 3];
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut g = rest;
            g[2][1] = bad;
            assert!(kinematic(g, 1., 0.).is_nan());
            assert!(kinematic(rest, bad, 0.5).is_nan());
            assert!(kinematic(rest, 1., bad).is_nan());
        }
        assert!(kinematic(rest, 0., 0.5).is_nan());
        assert!(kinematic(rest, -1., 0.5).is_nan());
        assert!(kinematic(rest, 1., -0.5).is_nan());
    }
}
