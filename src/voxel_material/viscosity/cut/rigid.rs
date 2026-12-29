//! Viscous work on a prescribed rigid body in a stationary grid.
use super::super::Region;
use super::{
    Axis, CutCellGeometry, MaterialViscosityWorkspace as Workspace, VoxelMaterialError as Error,
    VoxelMaterialState as State, multiply, patch_area,
};
use crate::CutCellWall;
use crate::voxel_material::{
    ViscosityReport, carried_mass, coordinate,
    moving::{Walls, fragments::Fragments},
};
pub(in crate::voxel_material::viscosity) use near::Marks;
use near::Near;

mod near;
mod patches;
#[cfg(test)]
mod tests;

impl Workspace {
    /// Advance the viscous stage on the disposable candidate at its new
    /// pose. The pivot in `wall` is the pivot at this pose. Interior friction
    /// is explicit, that in voxels with a wall implicit. The reaction is
    /// work-conjugate to the rigid motion. With no exterior work, prescribed
    /// power equals minus force dotted with centroid speed minus torque dotted
    /// with spin.
    pub(in crate::voxel_material) fn apply_rigid_wall(
        &mut self,
        state: &mut State,
        wall: Walls<'_>,
        fragments: Option<&Fragments>,
        dt: f64,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<ViscosityReport, Error> {
        if !dt.is_normal() || dt <= 0. {
            return Err(Error::InvalidTimeStep);
        }
        let cut = wall.validate(state)?;
        if state.geometry() != &self.grid {
            return Err(Error::GeometryMismatch);
        }
        if self.eddy.as_ref().is_some_and(|model| !model.bodies)
            || self.sst.is_some()
            || self.quadratic_outer
            || state.uses_wall_strips()
            || state.developed_axis.is_some()
        {
            return Err(Error::InvalidSettings);
        }
        self.reset();
        if let Some(model) = &mut self.eddy {
            model.prepare(state, &mut cancelled)?;
        }
        let marks = Marks::new(cut)?;
        self.assemble_bulk_with_wall(state, Region::Whole, Some(&marks), &mut cancelled)?;
        self.assemble_exterior_shear(state, Region::Whole, Some(&marks), &mut cancelled)?;
        // The rows next to the walls do not limit the step.
        let bound = self.spectral_bound();
        if multiply(dt, bound)? <= 1. {
            // The solver changes the rest of the workspace.
            let eddies = self.eddy.take();
            let viscosity = eddies.as_ref().map(|model| model.effective.as_slice());
            let result = Near::new(state, cut, wall, fragments, &marks, viscosity)
                .and_then(|near| near.solve(self, dt, &mut cancelled));
            self.eddy = eddies;
            result?;
        }
        // Partly covered faces lie in marked voxels, so the smaller mass
        // does not enter the bound.
        let mass = |s: &State, axis, p, _| carried_mass(s, axis, p);
        self.advance_with_mass(state, dt, bound, true, mass, cancelled)
            .map(|(report, _, _)| report)
    }

    /// Viscous load on each body in the last [Self::apply_rigid_wall], with
    /// moments about the common solid centroid at the same pose.
    pub(in crate::voxel_material) fn body_reactions(
        &self,
    ) -> &[crate::voxel_material::ForceTorque] {
        &self.body_reactions
    }
}
