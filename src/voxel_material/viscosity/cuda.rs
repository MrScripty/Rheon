//! Keep the geometry and mass model in one place on the host. The native
//! kernel only needs one integrated coefficient per cell and each dual mass.
use super::{
    Axis, MaterialViscosityWorkspace, Region, VoxelMaterialError, VoxelMaterialState, checked,
    in_order, multiply,
};
use crate::observation::CalculationStage;
use crate::voxel_material::{coordinate, moving::Walls};

/// Set every value from its index on all threads.
fn fill(
    values: &mut [f64],
    find: impl Fn(usize) -> Result<f64, VoxelMaterialError> + Sync,
) -> Result<(), VoxelMaterialError> {
    let stage = CalculationStage::FieldUpdate;
    crate::parallel::try_for_each_chunk_mut(values, stage, 2048, |start, values| {
        for (i, value) in values.iter_mut().enumerate() {
            *value = find(start + i)?;
        }
        Ok(())
    })
}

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
        moving: Option<Walls<'_>>,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<(), VoxelMaterialError> {
        // The first force buffer is longer than the cell field. Both scratch
        // sets are disposable until the native call has copied inputs out.
        // An empty channel uses the same native operator with full volumes.
        let grid = state.geometry();
        let mut weights = std::mem::take(&mut self.ku[0]);
        let result = fill(&mut weights[..grid.cell_len()], |i| {
            if state.solid_index(i)
                || matches!(region, Region::Exterior(..)) && region.covered(coordinate(grid, i))
            {
                // Zero also suppresses every mixed edge touching this cell.
                return Ok(0.);
            }
            let mu = checked(self.bulk_viscosity(state, i))?;
            multiply(mu, state.wet_volume(i))
        });
        self.ku[0] = weights;
        result?;
        for axis in Axis::ALL {
            if cancelled() {
                return Err(VoxelMaterialError::Cancelled);
            }
            let [nx, ny, _] = grid.face_counts(axis);
            fill(&mut self.row_bound[axis.index()], |i| {
                region.bound_mass(state, axis, [i % nx, i / nx % ny, i / (nx * ny)])
            })?;
        }
        let [dissipation, scale, power, tiny] = self
            .gpu
            .as_mut()
            .expect("CUDA selected")
            .get_mut()
            .assemble(
                self.grid.spacing(),
                state.periodic.0,
                moving.is_some(),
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
        let Some(walls) = moving else {
            return Ok(());
        };
        // The device leaves out the strains between a wall and a free face.
        in_order(
            self,
            3 * grid.cell_len(),
            cancelled,
            |this, i| {
                let p = coordinate(grid, i / 3);
                if region.covered(p) || state.solid_cell(p) {
                    return Ok(None);
                }
                let row = this.normal_strain(state, region, p, i % 3)?;
                Ok(row.0.iter().any(|dof| dof.mass == 0.).then_some(row))
            },
            |this, _, row| match row {
                Some((dofs, weight)) => this.rigid_normal(state, walls, &dofs, weight),
                None => Ok(()),
            },
        )
    }
}
