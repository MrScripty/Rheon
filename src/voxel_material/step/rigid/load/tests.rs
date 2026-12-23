//! Newton's third law in a periodic tank without gravity. Only the body
//! can change the momentum of the water there.
use super::super::{FreeBody, MovingCutTank};
use crate::voxel_material::{
    ForceTorque, MaterialPair, PressureBackend, RigidWallVelocity, VoxelMaterialConfig,
    VoxelMaterialPhysics,
};
use crate::{Axis, CollisionMesh, CutCellGeometry, GridGeometry, MeshPolicy, PressureSettings};

const N: usize = 16;
const CENTER: [f64; 3] = [0.4, 0.5, 0.5];

/// An octahedron with three unequal axes, turned about Z so that a
/// steady motion along X already produces a side force and a moment.
fn body() -> CollisionMesh {
    let (s, c) = 0.6_f64.sin_cos();
    let vertices = (0..6)
        .map(|i| {
            let mut q = [0.; 3];
            q[i / 2] = [0.33, 0.15, 0.21][i / 2] * if i % 2 == 0 { 1. } else { -1. };
            let turned = [c * q[0] - s * q[1], s * q[0] + c * q[1], q[2]];
            std::array::from_fn(|d| CENTER[d] + turned[d])
        })
        .collect();
    let faces = (0..8_usize)
        .map(|octant| {
            let [a, b, c] = [octant & 1, 2 + (octant >> 1 & 1), 4 + (octant >> 2)];
            if octant.count_ones() % 2 == 0 {
                [a, b, c]
            } else {
                [a, c, b]
            }
        })
        .collect();
    CollisionMesh::new(vertices, faces, MeshPolicy::TwoSidedSurface).unwrap()
}

fn tank(mesh: &CollisionMesh) -> MovingCutTank {
    let grid = GridGeometry::new([N as u64; 3], [1. / N as f64; 3], [0.; 3]).unwrap();
    let water = vec![1.; grid.cell_len()];
    let config = VoxelMaterialConfig {
        gravity: [0.; 3],
        pressure: PressureSettings {
            relative_residual: 1e-10,
            absolute_residual: 1e-13,
            divergence_limit: 1e-6,
            max_iterations: 2000,
        },
        memory_limit: 1 << 30,
    };
    let physics = VoxelMaterialPhysics {
        periodic_axes: [true; 3],
        ..VoxelMaterialPhysics::default()
    };
    let mut tank = MovingCutTank::with_fragments_in(
        grid,
        MaterialPair::water_air(),
        &water,
        config,
        physics,
        PressureBackend::Multigrid,
        |g, limit| CutCellGeometry::from_fragmented_bodies(g, &[mesh], limit),
    )
    .unwrap();
    tank.initialize_velocity(wall(CENTER), |_, _| 0.).unwrap();
    tank
}

fn wall(pivot_m: [f64; 3]) -> RigidWallVelocity {
    RigidWallVelocity {
        translation_m_s: [1., 0., 0.],
        angular_velocity_rad_s: [0.; 3],
        pivot_m,
    }
}

/// Momentum of the water in kg m/s from the masses between cell centres.
fn momentum(tank: &MovingCutTank) -> [f64; 3] {
    let state = tank.state();
    let grid = state.geometry();
    let half = |cell| 0.5 * state.wet_volume(cell) * state.density(cell).unwrap_or(0.);
    let mut total = [0.; 3];
    for cell in 0..grid.cell_len() {
        let p = [cell % N, cell / N % N, cell / (N * N)];
        for (d, total) in total.iter_mut().enumerate() {
            let mut q = p;
            q[d] = (p[d] + N - 1) % N;
            let face = grid.face_unchecked(Axis::ALL[d], p);
            let mass = half(cell) + half(grid.cell_unchecked(q));
            *total += mass * state.velocity(Axis::ALL[d])[face];
        }
    }
    total
}

fn size(v: [f64; 3]) -> f64 {
    v.iter().map(|x| x * x).sum::<f64>().sqrt()
}

#[test]
fn the_water_gains_the_momentum_that_the_body_reports() {
    let mut tank = tank(&body());
    let start = momentum(&tank);
    let mut pivot = CENTER;
    let mut impulse = [0.; 3];
    let mut end_only = [0.; 3];
    for _ in 0..N {
        let step = tank
            .step_up_to(0.2 / N as f64, |_| wall(pivot), |_| false)
            .unwrap();
        pivot[0] += step.dt;
        let load = tank.body_loads()[0];
        for d in 0..3 {
            impulse[d] += step.dt * load.total().force_n[d];
            end_only[d] += step.dt * load.pressure.force_n[d];
        }
    }
    let end = momentum(&tank);
    let gain: [f64; 3] = std::array::from_fn(|d| end[d] - start[d]);
    let miss = |impulse: [f64; 3]| size(std::array::from_fn(|d| gain[d] + impulse[d]));
    assert!(size(gain) > 5., "{gain:?}");
    assert!(miss(impulse) < 0.1 * size(gain), "{gain:?} {impulse:?}");
    // The end pressure alone misses a third of the exchange.
    assert!(miss(end_only) > 0.3 * size(gain), "{end_only:?}");
}

#[test]
fn a_coasting_body_and_the_water_keep_their_momentum() {
    let mesh = body();
    let mut tank = tank(&mesh);
    let density = MaterialPair::water_air().liquid().density();
    let mut body = FreeBody::uniform(&mesh, density).unwrap();
    body.velocity_m_s = [1., 0., 0.];
    let total = |tank: &MovingCutTank, body: &FreeBody| -> [f64; 3] {
        let water = momentum(tank);
        std::array::from_fn(|d| water[d] + body.mass_kg * body.velocity_m_s[d])
    };
    let start = total(&tank, &body);
    let mut time = 0.;
    for _ in 0..N {
        let step = tank
            .step_free_body_up_to(
                0.2 / N as f64,
                &mut body,
                |_, _| ForceTorque::default(),
                |_| false,
            )
            .unwrap();
        time += step.fluid.dt;
    }
    let end = total(&tank, &body);
    let drift = size(std::array::from_fn(|d| end[d] - start[d]));
    // The body turned over most of a third of its speed to the water.
    assert!(time > 0.19 && body.velocity_m_s[0] < 0.85);
    assert!(drift < 0.06 * size(start), "{start:?} {end:?}");
}
