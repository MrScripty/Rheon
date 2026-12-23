//! Uniform-grid laminar control shared by the two backward step drivers.
use super::Result;
use rheon::{
    Axis, GridGeometry, PressureSettings,
    voxel_material::{
        BackwardStep, MaterialProperties, MomentumTransport, OpenSstSimulation, PressureBackend,
        SstInflow, VoxelMaterialConfig,
    },
};
pub const NZ: usize = 4;
pub const RHO: f64 = 1.;
pub const NU: f64 = 0.01;
pub const RESERVOIR: SstInflow = SstInflow { k: 0., omega: 1. };

pub fn uniform(
    n_cells: usize,
    momentum: MomentumTransport,
    pressure_backend: PressureBackend,
) -> Result<OpenSstSimulation> {
    let n = n_cells as u64;
    let h = 1. / n as f64;
    let grid = GridGeometry::new([4 * n, 2 * n, NZ as u64], [h, h, 0.25], [0.; 3])?;
    let cells = grid.cell_len();
    let mut flow = OpenSstSimulation::new_with_backward_step(
        grid,
        VoxelMaterialConfig {
            gravity: [0.; 3],
            pressure: PressureSettings {
                relative_residual: 1e-10,
                absolute_residual: 1e-13,
                divergence_limit: 1e-7,
                max_iterations: 12000,
            },
            memory_limit: 512 << 20,
        },
        BackwardStep {
            lip: n_cells,
            height: n_cells,
            fluid: MaterialProperties::new(RHO, RHO * NU)?,
            inlet_speed_m_s: 1.,
            outlet_pressure_pa: 0.,
            inlet: RESERVOIR,
            outlet: RESERVOIR,
            momentum,
            pressure_backend,
        },
        &vec![RESERVOIR.k; cells],
        &vec![RESERVOIR.omega; cells],
    )?;
    flow.initialize_profiled_inlet(
        Axis::X,
        false,
        |axis, [_, j, _]| {
            let q = (j as f64 + 0.5) * h - 1.;
            if axis == Axis::X && q > 0. {
                4. * q * (1. - q)
            } else {
                0.
            }
        },
        |_, _| 0.,
    )?;
    Ok(flow)
}
