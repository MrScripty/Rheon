//! A spatially uniform pressure gradient enforces a fixed bulk speed on
//! each accepted step. Periodic pressure corrections telescope along it.
use super::{Error, ForcedCutReport, ForcedCutSimulation, Stage, State};
use crate::{
    Axis,
    voxel_material::{checked, divide, multiply, sum},
};

pub(in crate::voxel_material::step) struct ChannelDrive {
    axis: Axis,
    target: f64,
    work: f64,
    impulse: f64,
}

// Retain the low part of a large speed reduction on both devices.
pub(in crate::voxel_material::step) fn channel_change(
    initial: f64,
    target: f64,
) -> (f64, f64, f64) {
    let delta = target - initial;
    let remainder = if initial.abs() >= target.abs() {
        (-initial - delta) + target
    } else {
        (target - delta) - initial
    };
    (delta, remainder, initial * 0.5 + target * 0.5)
}

impl ChannelDrive {
    pub(in crate::voxel_material::step) fn apply(
        &mut self,
        state: &mut State,
        cancelled: &mut dyn FnMut(Stage) -> bool,
    ) -> Result<(), Error> {
        let d = self.axis.index();
        let grid = state.geometry();
        let count = grid.cell_len() as f64;
        let n = grid.counts()[d];
        let stride = grid.counts()[..d].iter().product::<usize>();
        let values = state.velocity(self.axis);
        // The upper periodic copy of a velocity has no separate mass.
        let total = sum(values
            .chunks_exact((n + 1) * stride)
            .flat_map(|line| line[..n * stride].iter().copied()))?;
        let initial = divide(total, count)?;
        let (delta, remainder, midpoint) = channel_change(initial, self.target);
        let mass = multiply(
            multiply(grid.cell_volume(), count)?,
            state.density(0).ok_or(Error::InvalidSettings)?,
        )?;
        self.impulse = multiply(mass, checked(delta)?)?;
        self.work = multiply(self.impulse, checked(midpoint)?)?;
        for (i, u) in state.velocity[d].iter_mut().enumerate() {
            if i % 4096 == 0 && cancelled(Stage::Gravity) {
                return Err(Error::Cancelled);
            }
            *u = checked((*u + delta) + remainder)?;
        }
        Ok(())
    }
}

impl ForcedCutSimulation {
    /// Maintain a prescribed mean tangential speed (m/s) in a periodic
    /// channel with zero configured gravity. The uniform speed increment
    /// acts after viscosity and before projection. It is recomputed when
    /// stability shortens a trial. The returned impulse on the fluid,
    /// divided by accepted time and volume, equals minus the mean pressure
    /// gradient. The periodic pressure field contains only the fluctuation.
    pub fn step_channel_at_bulk_speed(
        &mut self,
        requested_dt: f64,
        axis: Axis,
        speed_m_s: f64,
        mut cancelled: impl FnMut(Stage) -> bool,
    ) -> Result<ForcedCutReport, Error> {
        if !self.state().periodic_axes()[axis.index()]
            || self.inner.config.gravity != [0.; 3]
            || !speed_m_s.is_finite()
        {
            return Err(Error::InvalidSettings);
        }
        let mut drive = ChannelDrive {
            axis,
            target: speed_m_s,
            work: 0.,
            impulse: 0.,
        };
        let step =
            self.inner
                .advance_single(requested_dt, &mut cancelled, None, Some(&mut drive))?;
        self.eddy = self.inner.viscosity.channel_eddy_viscosity();
        let mut impulse_ns = [0.; 3];
        impulse_ns[axis.index()] = drive.impulse;
        Ok(ForcedCutReport {
            step,
            impulse_ns,
            work_j: drive.work,
        })
    }
}
