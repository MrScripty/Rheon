//! The part of the momentum transport that runs on the GPU: whole rows of
//! faces in open fluid. Every value agrees in every bit with [super::rows].
use super::super::VoxelMaterialError as Error;
use super::momentum::Dual;
use crate::voxel_material::{VoxelMaterialState as State, gamma, moving_share};
use rheon_cuda::{SweepInput, SweepWorkspace};

/// Allocated with the first step. Without room on the GPU the host moves all
/// of the momentum, with the same result.
#[derive(Default)]
pub(in crate::voxel_material) struct Device {
    native: Option<SweepWorkspace>,
    pub(in crate::voxel_material) full: bool,
    /// Number of speeds that the host did not have to compute.
    #[cfg(test)]
    pub(in crate::voxel_material) moved: usize,
}

fn failure(e: rheon_cuda::Error) -> Error {
    Error::CudaMomentumFailure(e.to_string())
}

impl Device {
    /// Copy the fields that all axes share. False without room for them.
    pub(super) fn begin(
        &mut self,
        state: &State,
        next: &State,
        flux: &[Vec<f64>; 3],
        (dt, max_volume_error_m3): (f64, f64),
        limited: bool,
    ) -> Result<bool, Error> {
        if self.full {
            return Ok(false);
        }
        let grid = state.geometry();
        let device = match &mut self.native {
            Some(device) => device,
            empty => match SweepWorkspace::new(grid.counts()) {
                Ok(device) => empty.insert(device),
                Err(_) => {
                    self.full = true;
                    return Ok(false);
                }
            },
        };
        let [liquid, gas] = [state.materials.liquid(), state.materials.gas()].map(|m| m.density());
        let stretch = state.stretch.as_deref();
        device
            .begin(SweepInput {
                parameters: [
                    dt,
                    grid.cell_volume(),
                    liquid,
                    gas,
                    gamma(512)?,
                    liquid.max(gas) * max_volume_error_m3,
                ],
                limited,
                flux: flux.each_ref().map(Vec::as_slice),
                fractions: [state.liquid_fraction(), next.liquid_fraction()],
                layers: stretch
                    .map(|s| [[0, 1, 2].map(|d| s.widths(d)), [0, 1, 2].map(|d| s.gaps(d))]),
            })
            .map_err(failure)?;
        Ok(true)
    }

    /// Weights and new speeds of the controls whose weight is NaN. The rest
    /// of `values`, and what the GPU leaves to the host, becomes NaN.
    /// `plain` is any one of these controls.
    pub(super) fn momentum(
        &mut self,
        dual: &Dual<'_>,
        next: &State,
        plain: [usize; 3],
        [weights, initial, values]: [&mut [f64]; 3],
    ) -> Result<f64, Error> {
        // All of these controls lie between full voxels and open faces.
        let share = moving_share(&[dual.state, next], dual.axis, plain);
        let device = self.native.as_mut().ok_or(Error::GeometryMismatch)?;
        let error = device
            .momentum(
                dual.axis.index(),
                share,
                weights,
                [initial, dual.shift],
                values,
            )
            .map_err(failure)?;
        #[cfg(test)]
        {
            self.moved += values.iter().filter(|v| !v.is_nan()).count();
        }
        Ok(error)
    }
}
