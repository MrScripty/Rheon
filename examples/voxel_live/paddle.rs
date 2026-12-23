//! Solid blade on a fixed world grid. The prescribed angular speed in
//! each interval integrates to the requested endpoint, including retries.
use rheon::{
    CollisionMesh, GridGeometry, MeshPolicy,
    voxel_material::{
        MaterialPair, MovingCutStep, MovingCutTank, PressureBackend, RigidWallVelocity,
        VoxelMaterialConfig, VoxelMaterialError as Error, VoxelMaterialPhysics,
    },
};
use std::f64::consts::TAU;

pub fn build(
    grid: GridGeometry,
    config: VoxelMaterialConfig,
    backend: PressureBackend,
) -> Result<MovingCutTank, Box<dyn std::error::Error>> {
    let vertices = (0..8)
        .map(|i| {
            [
                [0.44, 0.64][i & 1],
                [0.02, 0.16][(i >> 1) & 1],
                [0.375, 0.425][(i >> 2) & 1],
            ]
        })
        .collect();
    let faces = vec![
        [0, 4, 6],
        [0, 6, 2],
        [1, 3, 7],
        [1, 7, 5],
        [0, 1, 5],
        [0, 5, 4],
        [2, 6, 7],
        [2, 7, 3],
        [0, 2, 3],
        [0, 3, 1],
        [4, 5, 7],
        [4, 7, 6],
    ];
    let blade = CollisionMesh::new(vertices, faces, MeshPolicy::ConvexSolid)?;
    let initial = vec![0.; grid.cell_len()];
    let mut tank = MovingCutTank::new_with_fragmented_prism(
        grid,
        MaterialPair::water_air(),
        &initial,
        config,
        VoxelMaterialPhysics::default(),
        backend,
        &blade,
    )?;
    tank.initialize_liquid_half_space([0., 1., 0.], 0.095)?;
    Ok(tank)
}

pub fn advance(
    tank: &mut MovingCutTank,
    swing: f64,
    mut dt: f64,
) -> Result<(MovingCutStep, usize), Error> {
    let time = tank.state().time();
    let angle = |t: f64| 0.5 * swing * (1. - (TAU * t).cos());
    // Match the maximum requested interval to the cell width. At 60/m
    // this avoids repeatedly rejecting a 1/240 s step on the fine grid.
    dt = dt.min(tank.state().geometry().spacing()[0] / 8.);
    let step = tank.step_up_to(
        dt,
        |dt| {
            let mean = (angle(time + dt) - angle(time)) / dt;
            RigidWallVelocity {
                translation_m_s: [0.; 3],
                angular_velocity_rad_s: [0., -mean, 0.],
                pivot_m: [0.4, 0., 0.4],
            }
        },
        |_| false,
    )?;
    Ok((step, step.retries))
}
