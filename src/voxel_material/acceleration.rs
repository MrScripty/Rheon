//! Work of a supplied acceleration on free velocities in a sealed box.
use super::{VoxelMaterialError as Error, VoxelMaterialState as State, checked, multiply};
use crate::Axis;

#[derive(Default, Clone, Copy)]
pub(super) struct Total {
    pub(super) value: f64,
    correction: f64,
    pub(super) absolute: f64,
}
impl Total {
    pub(super) fn add(&mut self, x: f64) {
        let term = x - self.correction;
        let next = self.value + term;
        self.correction = (next - self.value) - term;
        self.value = next;
        self.absolute += x.abs();
    }
    pub(super) fn result(self) -> Result<f64, Error> {
        checked(self.absolute)?;
        checked(self.value)
    }
}

#[derive(Default)]
pub(super) struct Body {
    pub(super) impulse: [Total; 3],
    pub(super) work: Total,
}

/// The caller supplies the inertia and the scale from stored speed to
/// aperture speed. The body impulse acts before this change of variables.
pub(super) fn apply(
    trial: &mut State,
    dt: f64,
    acceleration: [&[f64]; 3],
    gravity: [f64; 3],
    mut metric: impl FnMut(&State, Axis, usize) -> Result<(f64, f64), Error>,
    mut cancelled: impl FnMut() -> bool,
) -> Result<Body, Error> {
    let mut body = Body::default();
    for axis in Axis::ALL {
        let d = axis.index();
        if acceleration[d].len() != trial.velocity[d].len() {
            return Err(Error::LengthMismatch);
        }
        let counts = trial.grid.counts();
        let stride = counts[..d].iter().product::<usize>();
        for (i, &a) in acceleration[d].iter().enumerate() {
            if i % 16384 == 0 && cancelled() {
                return Err(Error::Cancelled);
            }
            checked(a)?;
            // The two copies of a periodic face carry one impulse. Check
            // the supplied trace before restoring the duplicate velocity.
            if trial.periodic.0[d] && (i / stride) % (counts[d] + 1) == counts[d] {
                if a != acceleration[d][i - stride * counts[d]] {
                    return Err(Error::InvalidSettings);
                }
                continue;
            }
            let (mass, scale) = metric(trial, axis, i)?;
            if mass == 0. {
                if a != 0. {
                    return Err(Error::InvalidSettings);
                }
                continue;
            }
            let v = &mut trial.velocity[d][i];
            let dv = multiply(dt, checked(a + gravity[d])?)?;
            let impulse = multiply(mass, dv)?;
            let next = checked(*v + dv)?;
            body.impulse[d].add(impulse);
            body.work
                .add(multiply(impulse, checked(0.5 * *v + 0.5 * next)?)?);
            *v = multiply(next, scale)?;
        }
        trial
            .periodic
            .copy_seam(&trial.grid, axis, &mut trial.velocity[d]);
    }
    Ok(body)
}
