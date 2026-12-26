//! Stands in for the GPU transport in a build without it.
use super::super::VoxelMaterialError as Error;
use super::momentum::Dual;
use crate::voxel_material::VoxelMaterialState as State;

pub(in crate::voxel_material) enum Device {}

impl Device {
    pub(super) fn begin(
        &mut self,
        _: &State,
        _: &State,
        _: &[Vec<f64>; 3],
        _: (f64, f64),
        _: bool,
    ) -> Result<bool, Error> {
        match *self {}
    }

    pub(super) fn momentum(
        &mut self,
        _: &Dual<'_>,
        _: &State,
        _: [usize; 3],
        _: [&mut [f64]; 3],
    ) -> Result<f64, Error> {
        match *self {}
    }
}
