//! Keep the geometry and mass model in one place on the host. The native
//! kernel only needs one integrated coefficient per cell and each dual mass.
use super::{
    Axis, MaterialViscosityWorkspace, Region, VoxelMaterialError, VoxelMaterialState, checked,
    multiply,
};

/// A value that only its exclusive owner can use. The device handle cannot
/// be shared between threads. This wrapper lets many threads read the host
/// fields beside it. It never locks.
pub(super) struct Exclusive<T>(std::sync::Mutex<T>);

impl<T> Exclusive<T> {
    fn new(value: T) -> Self {
        Self(std::sync::Mutex::new(value))
    }

    fn get_mut(&mut self) -> &mut T {
        self.0
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

fn failure(error: rheon_cuda::Error) -> VoxelMaterialError {
    VoxelMaterialError::CudaViscosityFailure(error.to_string())
}

impl MaterialViscosityWorkspace {
    pub(crate) fn enable_cuda(&mut self, bytes: usize) -> Result<(), VoxelMaterialError> {
        if self.gpu.is_none() {
            let device =
                rheon_cuda::CutWorkspace::new(self.grid.counts(), bytes).map_err(failure)?;
            self.gpu = Some(Exclusive::new(device));
        }
        Ok(())
    }

    pub(in crate::voxel_material) fn uses_device(&self) -> bool {
        self.gpu.is_some()
    }

    pub(in crate::voxel_material) fn device(&mut self) -> Option<&mut rheon_cuda::CutWorkspace> {
        self.gpu.as_mut().map(Exclusive::get_mut)
    }

    pub(super) fn assemble_cuda(
        &mut self,
        state: &VoxelMaterialState,
        region: Region,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<(), VoxelMaterialError> {
        // The first force buffer is longer than the cell field. Both scratch
        // sets are disposable until the native call has copied inputs out.
        // An empty channel uses the same native operator with full volumes.
        for i in 0..self.grid.cell_len() {
            if i % 4096 == 0 && cancelled() {
                return Err(VoxelMaterialError::Cancelled);
            }
            if state.solid_index(i)
                || matches!(region, Region::Exterior(..))
                    && region.covered(crate::voxel_material::coordinate(&self.grid, i))
            {
                // Zero also suppresses every mixed edge touching this cell.
                self.ku[0][i] = 0.;
                continue;
            }
            let mu = checked(self.bulk_viscosity(state, i))?;
            self.ku[0][i] = multiply(mu, state.wet_volume(i))?;
        }
        for axis in Axis::ALL {
            let d = axis.index();
            let [nx, ny, nz] = self.grid.face_counts(axis);
            for k in 0..nz {
                if cancelled() {
                    return Err(VoxelMaterialError::Cancelled);
                }
                for j in 0..ny {
                    for i in 0..nx {
                        let p = [i, j, k];
                        self.row_bound[d][self.grid.face_unchecked(axis, p)] =
                            region.bound_mass(state, axis, p)?;
                    }
                }
            }
        }
        let [dissipation, scale, power, tiny] = self
            .gpu
            .as_mut()
            .expect("CUDA selected")
            .get_mut()
            .assemble(
                self.grid.spacing(),
                state.periodic.0,
                state.velocity.each_ref().map(Vec::as_slice),
                self.ku.each_mut().map(Vec::as_mut_slice),
                self.row_bound.each_mut().map(Vec::as_mut_slice),
            )
            .map_err(failure)?;
        if cancelled() {
            return Err(VoxelMaterialError::Cancelled);
        }
        if dissipation < 0. || scale < 0. || tiny < 0. {
            return Err(VoxelMaterialError::ArithmeticFailure);
        }
        self.dissipation = checked(dissipation)?;
        self.strain_work_scale = checked(scale)?;
        self.prescribed_power = checked(power)?;
        self.power_roundoff.tiny = checked(tiny)?;
        Ok(())
    }
}
