//! Rest state for inviscid pressure comparisons.
#[path = "pressure_geometry.rs"]
mod pressure_geometry;
use super::{RHO, Result, SOLID};
pub use pressure_geometry::{LIMIT, SETTINGS};
use rheon::voxel_material::{
    MaterialPair, MaterialProperties, PressureBackend, VoxelMaterialConfig,
    VoxelMaterialSimulation as Simulation,
};

pub fn fixture(n: usize, shift_m: f64) -> Result<Simulation> {
    let cut = pressure_geometry::geometry(n, shift_m)?;
    let grid = cut.geometry().clone();
    let fluid = MaterialProperties::new(RHO, 0.)?;
    Ok(Simulation::new_with_cut_cells(
        grid,
        MaterialPair::new(fluid, fluid),
        &vec![1.; n.pow(3)],
        VoxelMaterialConfig {
            pressure: SETTINGS,
            memory_limit: LIMIT,
            gravity: [0.; 3],
        },
        Default::default(),
        PressureBackend::Cpu,
        &cut,
    )?)
}
