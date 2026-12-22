//! Phase transport is part of the immutable recipe. Keep the numerical
//! owner private so that stepping cannot bypass the selected method.
use super::{
    CutModel, GridGeometry, MomentumTransport, OpenBoundaries, RunSetError, SolidBox, SolidMask,
    VoxelMaterialError, VoxelMaterialSimulation,
};
use rheon::voxel_material::{GeometricTank, VoxelMaterialStage, VoxelMaterialStepReport};
use std::ops::Deref;

pub(crate) fn validate_geometric_interface(
    momentum: MomentumTransport,
    thermal: bool,
    miscible: bool,
    local_transport: bool,
) -> Result<(), &'static str> {
    if momentum != MomentumTransport::DonorCell {
        return Err("Select donor-cell momentum to use PLIC interface transport.");
    }
    if thermal {
        return Err("Disable heat transfer to use PLIC interface transport.");
    }
    if miscible {
        return Err("Choose water and air or two immiscible liquids to use PLIC.");
    }
    if local_transport {
        return Err("Disable local cut-cell transport substeps to use PLIC interface substeps.");
    }
    Ok(())
}

pub(crate) fn with_interface_payload(
    base: usize,
    grid: &GridGeometry,
    periodic_axes: [bool; 3],
    open: OpenBoundaries,
    solid_box: Option<SolidBox>,
    solid_mask: Option<&SolidMask>,
    cut: Option<&CutModel>,
) -> Result<usize, RunSetError> {
    let extra = GeometricTank::interface_substeps_geometry_payload(
        grid,
        periodic_axes,
        open,
        solid_box,
        solid_mask,
        cut.map(CutModel::geometry),
    )
    .map_err(RunSetError::VoxelPressure)?;
    base.checked_add(extra)
        .ok_or(RunSetError::Invalid("voxel interface payload capacity"))
}

enum Solver {
    Standard(VoxelMaterialSimulation),
    Geometric(GeometricTank),
}

/// The owner exposes the accepted simulation to existing read-only
/// recording, inspection and presentation code.
pub struct RunSimulation(Solver);

impl RunSimulation {
    pub(super) fn new(
        sim: VoxelMaterialSimulation,
        geometric_interface: bool,
    ) -> Result<Self, RunSetError> {
        let solver = if geometric_interface {
            Solver::Geometric(
                GeometricTank::with_interface_substeps(sim).map_err(RunSetError::VoxelPressure)?,
            )
        } else {
            Solver::Standard(sim)
        };
        Ok(Self(solver))
    }

    pub fn step(
        &mut self,
        dt: f64,
        cancelled: impl FnMut(VoxelMaterialStage) -> bool,
    ) -> Result<VoxelMaterialStepReport, VoxelMaterialError> {
        match &mut self.0 {
            Solver::Standard(sim) => sim.step(dt, cancelled),
            Solver::Geometric(tank) => tank.step(dt, cancelled),
        }
    }
}

impl Deref for RunSimulation {
    type Target = VoxelMaterialSimulation;

    fn deref(&self) -> &Self::Target {
        match &self.0 {
            Solver::Standard(sim) => sim,
            Solver::Geometric(tank) => tank.simulation(),
        }
    }
}
