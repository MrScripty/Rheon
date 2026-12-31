//! Forces of the fluid on every body in a moving tank.
use super::{Error, ForceTorque, MovingCutTank, checked};
use crate::CutCellGeometry;
use crate::voxel_material::moving::{
    Walls,
    fragments::{Fragments, Interval},
};
use crate::voxel_material::pressure::coupling::{Motion, hydrostatic_defect, pressure_loads};
use crate::voxel_material::{RigidWallVelocity, VoxelMaterialState as State};

/// Load of water and air on one body at the end of an accepted step.
/// Moments act about `motion.pivot_m`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BodyLoad {
    /// Velocity of the body and the pivot at the end pose.
    pub motion: RigidWallVelocity,
    /// Pressure that moves the fluid out of the way during the step. Mean
    /// over both poses. Holds most of the added mass of a driven body and
    /// the little momentum that fluid leaves directly at the wall.
    pub transport_pressure: ForceTorque,
    /// Pressure at the end of the step, taken at the cell centres.
    pub pressure: ForceTorque,
    /// Weight of fluid between the cell centres and the actual surface.
    /// Completes the buoyancy of partly filled cells.
    pub hydrostatic: ForceTorque,
    /// Friction and viscous normal stress.
    pub viscosity: ForceTorque,
}

impl BodyLoad {
    /// Sum of all contributions.
    pub fn total(&self) -> ForceTorque {
        let parts = [
            self.transport_pressure,
            self.pressure,
            self.hydrostatic,
            self.viscosity,
        ];
        let sum = |pick: fn(&ForceTorque) -> [f64; 3]| {
            std::array::from_fn(|d| parts.iter().map(|p| pick(p)[d]).sum())
        };
        ForceTorque {
            force_n: sum(|p| p.force_n),
            torque_n_m: sum(|p| p.torque_n_m),
        }
    }

    /// Power that the fluid delivers to the body in watts. Negative for a
    /// pump or a propeller, positive for a turbine.
    pub fn power_w(&self) -> f64 {
        let load = self.total();
        let dot = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
        dot(load.force_n, self.motion.translation_m_s)
            + dot(load.torque_n_m, self.motion.angular_velocity_rad_s)
    }
}

/// Load of the transport pressure on each body about its pivot. Its
/// impulse enters the momentum of the fluid before transport.
pub(super) fn sweep(
    state: &State,
    next: &CutCellGeometry,
    parts: Option<(&Interval, &[[f64; crate::cut_cell::MAX_PARTS]])>,
    pressure: &[f64],
    walls: Walls<'_>,
    dt: f64,
) -> Result<Vec<Motion>, Error> {
    let old = state.cut_cell_geometry().ok_or(Error::GeometryMismatch)?;
    let ends = walls.0.iter().map(|wall| wall.at(dt));
    let ends = ends.collect::<Result<Vec<_>, _>>()?;
    let first = parts.map(|(data, p)| (&data.old.geometry, p));
    let last = parts.map(|(data, p)| (&data.next.geometry, p));
    let stretch = state.stretch.as_deref();
    let mut loads = pressure_loads(old, stretch, pressure, first, walls.0)?;
    for (a, b) in loads
        .iter_mut()
        .zip(pressure_loads(next, stretch, pressure, last, &ends)?)
    {
        for (a, b) in a.iter_mut().zip(b) {
            *a = checked(0.5 * *a + 0.5 * b)?;
        }
    }
    Ok(loads)
}

/// `reactions` holds the viscous loads about the common solid centroid.
pub(super) fn measure(
    state: &State,
    fragments: Option<&Fragments>,
    walls: &[RigidWallVelocity],
    (swept, reactions): (&[Motion], &[ForceTorque]),
    gravity: [f64; 3],
) -> Result<Vec<BodyLoad>, Error> {
    let cut = state.cut_cell_geometry().ok_or(Error::GeometryMismatch)?;
    let center = cut.solid_centroid_m();
    let parts = fragments.map(|f| (&f.geometry, f.pressure.as_slice()));
    let pressures = pressure_loads(cut, state.stretch.as_deref(), &state.pressure, parts, walls)?;
    let mut loads = Vec::with_capacity(walls.len());
    for (id, ((&motion, pressure), viscous)) in
        walls.iter().zip(pressures).zip(reactions).enumerate()
    {
        let pivot = motion.pivot_m;
        let input = fragments.map(|f| f.input(false, 0));
        let head = hydrostatic_defect(state, input, id, pivot, gravity)?;
        let arm = std::array::from_fn(|d| center[d] - pivot[d]);
        let shift = super::free::cross(arm, viscous.force_n);
        let mut viscosity = *viscous;
        for (t, s) in viscosity.torque_n_m.iter_mut().zip(shift) {
            *t = checked(*t + s)?;
        }
        loads.push(BodyLoad {
            motion,
            transport_pressure: super::free::load(swept[id]),
            pressure: super::free::load(pressure),
            hydrostatic: super::free::load(head),
            viscosity,
        });
    }
    Ok(loads)
}

impl MovingCutTank {
    /// Forces, torques and power of the last accepted step for each body,
    /// in constructor order. Empty before the first step.
    pub fn body_loads(&self) -> &[BodyLoad] {
        &self.loads
    }
}

#[cfg(test)]
pub(super) mod tests;
