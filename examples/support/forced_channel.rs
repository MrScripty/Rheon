//! Matched solver settings for the parallel and mixed channel tests.
use super::{LIMIT, Result};
use rheon::{
    GridGeometry, PressureSettings,
    voxel_material::{
        ForcedCutSimulation, MaterialPair, MaterialProperties, MomentumTransport, NoSlipWalls,
        PressureBackend, VoxelMaterialConfig, VoxelMaterialPhysics, VoxelMaterialSimulation,
    },
};

pub const MU: f64 = 0.002;
pub const RHO: f64 = 2.;

pub fn backend(name: &str) -> Result<PressureBackend> {
    match name {
        "cpu-mg" => Ok(PressureBackend::Multigrid),
        "cuda-mg" => Ok(PressureBackend::CudaMultigrid),
        _ => Err("expected cpu-mg or cuda-mg".into()),
    }
}

pub fn channel(
    grid: &GridGeometry,
    d: usize,
    backend: PressureBackend,
    quadratic: bool,
    momentum_transport: MomentumTransport,
) -> Result<ForcedCutSimulation> {
    let fluid = MaterialProperties::new(RHO, MU)?;
    let mut periodic_axes = [true; 3];
    periodic_axes[d] = false;
    let mut no_slip_walls = NoSlipWalls::default();
    no_slip_walls.0[d] = [true; 2];
    let base = VoxelMaterialSimulation::new_with_pressure_backend(
        grid.clone(),
        MaterialPair::new(fluid, fluid),
        &vec![0.; grid.cell_len()],
        VoxelMaterialConfig {
            pressure: PressureSettings {
                relative_residual: 1e-11,
                absolute_residual: 1e-13,
                divergence_limit: 1e-7,
                max_iterations: 2000,
            },
            gravity: [0.; 3],
            memory_limit: LIMIT,
        },
        VoxelMaterialPhysics {
            periodic_axes,
            no_slip_walls,
            momentum_transport,
            ..Default::default()
        },
        backend,
    )?;
    let mut sim = ForcedCutSimulation::new_channel(base)?;
    if quadratic {
        sim.enable_quadratic_outer_walls()?;
    }
    if backend.is_cuda() {
        sim.enable_cuda_viscosity(LIMIT)?;
    }
    if sim.uses_cuda_viscosity() != backend.is_cuda() {
        return Err("channel viscosity backend mismatch".into());
    }
    Ok(sim)
}
