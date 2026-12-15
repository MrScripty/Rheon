//! Cut-wall shear contributes a nonnegative subset of the explicit viscous
//! loss. Check at each accepted step before publishing or averaging samples.
use std::error::Error;

pub(super) fn check_power(watts: &[f64], total: f64, budget: f64) -> Result<(), Box<dyn Error>> {
    if !total.is_finite() || total < 0. || !budget.is_finite() || budget < 0. {
        return Err("invalid viscous dissipation or work budget".into());
    }
    let mut sum = 0.;
    let mut lost = 0.;
    for &w in watts {
        if !w.is_finite() || w < 0. {
            return Err("invalid patch dissipation".into());
        }
        let value = w - lost;
        let next = sum + value;
        lost = (next - sum) - value;
        sum = next;
    }
    if !sum.is_finite() || sum - total > budget {
        return Err("wall dissipation exceeds the explicit viscous loss".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_patch_must_fit_the_total_power_budget() {
        check_power(&[0.25, 0., 0.75], 1., 0.).unwrap();
        check_power(&[1.0 + f64::EPSILON], 1., f64::EPSILON).unwrap();
        for pair in [
            [-0.25, 0.5],
            [0.5, 0.51],
            [f64::NAN, 0.],
            [0., f64::INFINITY],
        ] {
            assert!(check_power(&pair, 1., 0.).is_err());
        }
        for total in [-1., f64::NAN, f64::INFINITY] {
            assert!(check_power(&[0.], total, 0.).is_err());
            assert!(check_power(&[0.], 1., total).is_err());
        }
    }
}
