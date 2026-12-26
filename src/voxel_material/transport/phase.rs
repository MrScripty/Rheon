//! Donor tails can become subnormal even when mass, density and volume rates
//! are well resolved. Keep gradual underflow in the dimensionless scalar and
//! its reductions. No fraction cutoff or change to the mixture mass gates.
use super::super::{Compensated, VoxelMaterialError as Error, checked, compensated, gamma, upper};
use crate::{Axis, GridGeometry};

// Compressive minmod trace for a straight, open, uncut duct. Only the
// oscillating-inlet owner opts into this. The same trace supplies both
// cells, the material flux and hence the dual momentum mass transfer.
// With neighbors in [0,1], the change from the donor f is bounded by
// min(f,1-f). Inflow and outflow Courant sums are each at most 1/2,
// so even simultaneous worst-case incoming and outgoing changes cannot
// remove more liquid or gas than is present. Leave room for roundoff.
pub(super) fn limited_trace(
    grid: &GridGeometry,
    fractions: &[f64],
    axis: Axis,
    face: [usize; 3],
    q: f64,
    f: f64,
) -> f64 {
    let d = axis.index();
    let n = grid.counts()[d];
    let i = face[d];
    let (mut back, mut ahead) = (face, face);
    (back[d], ahead[d]) = if q > 0. && i >= 2 && i < n {
        (i - 2, i)
    } else if q < 0. && i > 0 && i + 1 < n {
        (i + 1, i - 1)
    } else {
        return f;
    };
    let left = f - fractions[grid.cell_unchecked(back)];
    let right = fractions[grid.cell_unchecked(ahead)] - f;
    if left.is_sign_positive() != right.is_sign_positive() {
        return f;
    }
    let change = left.abs().min(right.abs()).copysign(left);
    f + (1. - 64. * f64::EPSILON) * change
}

pub(in crate::voxel_material) fn phase_sum(
    values: impl Iterator<Item = f64>,
) -> Result<f64, Error> {
    compensated(values.map(Ok), scalar)
}

/// Compensated sum of terms that can be subnormal.
#[derive(Default)]
pub(super) struct Total(Compensated);

impl Total {
    pub(super) fn add(&mut self, value: f64) -> Result<(), Error> {
        self.0.add_with(value, &scalar)
    }
    pub(super) fn value(&self) -> Result<f64, Error> {
        scalar(self.0.total + self.0.correction)
    }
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
