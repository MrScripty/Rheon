use super::{MaterialProjectionWorkspace, PressureData, ProjectedVelocity};
use crate::voxel_material::{VoxelMaterialError, VoxelMaterialState, divide, face_mass, multiply};
use crate::{Axis, PressureSettings};

impl MaterialProjectionWorkspace {
    /// Compare the mass-adjoint pressure gradient with [`Self::project`] on
    /// the same predictor. This diagnostic only returns a borrowed candidate.
    /// It never changes the state or selects a gradient for time stepping.
    ///
    /// On an interior link of open area `A` and staggered mass `M`, pressure
    /// contributes acceleration `-A (p_right - p_left) / M`. This can upset
    /// hydrostatic balance under uniform gravity near cut cells. Exterior
    /// pressure faces and periodic seams retain the bulk fluid density.
    ///
    /// Requires a cut mesh (`GeometryMismatch` otherwise) and a single pure
    /// phase in all wet cells, stationary geometry and no refinement interface
    /// (`UnsupportedPressureBalance` otherwise). The usual cancellation,
    /// pressure and divergence checks apply.
    pub fn project_cut_mass_adjoint<'a>(
        &'a mut self,
        state: &VoxelMaterialState,
        predictor: [&[f64]; 3],
        dt: f64,
        settings: PressureSettings,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<ProjectedVelocity<'a>, VoxelMaterialError> {
        self.check_projection(state, &mut cancelled)?;
        let bulk = state.pressure_work_density()?;
        self.mass_adjoint_densities(state, bulk)?;
        self.project_with_densities(
            state,
            predictor,
            dt,
            settings,
            PressureData::Physical,
            cancelled,
        )
    }

    pub(super) fn mass_adjoint_densities(
        &mut self,
        state: &VoxelMaterialState,
        bulk: f64,
    ) -> Result<(), VoxelMaterialError> {
        let cut = state
            .cut_cell_geometry()
            .ok_or(VoxelMaterialError::GeometryMismatch)?;
        for axis in Axis::ALL {
            let d = axis.index();
            let h = self.grid.spacing()[d];
            let areas = cut.open_areas(axis);
            let [nx, ny, nz] = self.grid.face_counts(axis);
            for k in 0..nz {
                for j in 0..ny {
                    for i in 0..nx {
                        let p = [i, j, k];
                        let face = self.grid.face_unchecked(axis, p);
                        let area = areas[face];
                        let rho = if area > 0. && p[d] > 0 && p[d] < self.grid.counts()[d] {
                            // The operator divides by rho*h for acceleration
                            // and uses A/(rho*h) = A²/M in the pressure matrix.
                            let mass = face_mass(state, state.liquid_fraction(), axis, p)?;
                            divide(mass, multiply(area, h)?)?
                        } else {
                            bulk
                        };
                        if !rho.is_normal() || !(rho * self.grid.cell_volume()).is_normal() {
                            return Err(VoxelMaterialError::ArithmeticFailure);
                        }
                        self.face_density[d][face] = rho;
                    }
                }
            }
        }
        Ok(())
    }
}
