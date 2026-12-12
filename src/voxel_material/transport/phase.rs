//! Donor tails can become subnormal even when mass, density and volume rates
//! are well resolved. Keep gradual underflow in the dimensionless scalar and
//! its reductions. No fraction cutoff or change to the mixture mass gates.
use super::super::{VoxelMaterialError as Error, checked, compensated, gamma, upper};

pub(in crate::voxel_material) fn phase_sum(
    values: impl Iterator<Item = f64>,
) -> Result<f64, Error> {
    compensated(values.map(Ok), scalar)
}

pub(super) fn scalar(x: f64) -> Result<f64, Error> {
    if x.is_finite() {
        Ok(x)
    } else {
        Err(Error::ArithmeticFailure)
    }
}

pub(super) fn scale(old: f64, courant: f64, magnitude: f64) -> Result<f64, Error> {
    let result = old + courant * magnitude;
    if result > 0. || (courant > 0. && magnitude > 0.) {
        scalar(result.next_up())
    } else {
        scalar(result)
    }
}

// When the relative allowance underflows, add one minimum binary64
// spacing per operation. Keep this identical to cut_phase.cuh.
pub(super) fn local_roundoff(scale: f64) -> Result<f64, Error> {
    let mut budget = gamma(64)? * scale;
    if budget < f64::MIN_POSITIVE {
        budget += f64::from_bits(64);
    }
    scalar(budget.next_up())
}

// Physical budgets are normal or zero. Round a positive underflowing
// bound outward, never a field or a transported quantity.
fn normal_bound(x: f64) -> Result<f64, Error> {
    if x < f64::MIN_POSITIVE {
        Ok(f64::MIN_POSITIVE)
    } else {
        checked(x)
    }
}

pub(super) fn volume_roundoff(volume: f64, scale: f64) -> Result<f64, Error> {
    if scale == 0. {
        return Ok(0.);
    }
    let relative = gamma(64)? * scale;
    let bound = if relative < f64::MIN_POSITIVE {
        volume * local_roundoff(scale)?
    } else {
        gamma(64)? * (volume * scale)
    };
    upper(normal_bound(bound)?)
}

pub(super) fn residual_volume(dt: f64, trace: f64, residual: f64) -> Result<f64, Error> {
    if trace == 0. || residual == 0. {
        return Ok(0.);
    }
    let weighted = dt * trace;
    // Round outward before multiplying by a possibly large residual.
    let weighted = if weighted < f64::MIN_POSITIVE {
        weighted.next_up()
    } else {
        weighted
    };
    normal_bound(weighted * residual)
}

pub(super) fn transfer_roundoff(terms: usize, moved: f64) -> Result<f64, Error> {
    if moved == 0. {
        return Ok(0.);
    }
    upper(normal_bound(gamma(terms)? * moved)?)
}
