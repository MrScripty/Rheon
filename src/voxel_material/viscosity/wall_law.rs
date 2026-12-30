//! Law of the wall for smooth walls. Reichardt (1951) joins the linear profile
//! at the wall to the logarithmic one:
//! u⁺ = ln(1 + κ y⁺) / κ + 7.8 (1 − e^(−y⁺/11) − y⁺/11 e^(−y⁺/3)).

const KAPPA: f64 = 0.41;

fn speed(y: f64) -> f64 {
    (KAPPA * y).ln_1p() / KAPPA + 7.8 * (1. - (-y / 11.).exp() - y / 11. * (-y / 3.).exp())
}

fn slope(y: f64) -> f64 {
    1. / (1. + KAPPA * y) + 7.8 / 11. * ((-y / 11.).exp() - (-y / 3.).exp() * (1. - y / 3.))
}

/// Friction over that of a linear profile with the same `reynolds` number,
/// which is speed times distance over kinematic viscosity. At least one.
pub(in crate::voxel_material) fn factor(reynolds: f64) -> f64 {
    // The profile is linear up to y⁺ = 1 within 1%.
    if reynolds.is_nan() || reynolds <= 1. {
        return 1.;
    }
    // Solve y⁺ u⁺(y⁺) = Re. The left side grows with an increasing slope in
    // logarithms between one and two, so Newton's method converges.
    let target = reynolds.ln();
    let mut log = 0.5 * target;
    for _ in 0..50 {
        let y = log.exp();
        let u = speed(y);
        let error = log + u.ln() - target;
        log -= error / (1. + y * slope(y) / u);
        if error.abs() < 1e-13 {
            break;
        }
    }
    let y = log.exp();
    (y * y / reynolds).max(1.)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_factor_inverts_the_profile() {
        for y in [1.5, 5., 11., 30., 100., 1e3, 1e5] {
            let reynolds = y * speed(y);
            let expected = (y / speed(y)).max(1.);
            assert!((factor(reynolds) / expected - 1.).abs() < 1e-10, "{y}");
        }
        // u⁺ = ln(y⁺) / 0.41 + 5.2 within the usual scatter of measurements.
        for y in [100_f64, 1e3, 1e4] {
            assert!((speed(y) - y.ln() / KAPPA - 5.2).abs() < 0.6, "{y}");
        }
    }

    #[test]
    fn slow_flow_keeps_its_friction() {
        assert_eq!(factor(0.), 1.);
        assert_eq!(factor(0.9), 1.);
        assert!(factor(20.) < 1.05);
        let mut last = 1.;
        for i in 0..200 {
            let next = factor(1.1_f64.powi(i));
            assert!(next >= last && next.is_finite());
            last = next;
        }
    }
}
