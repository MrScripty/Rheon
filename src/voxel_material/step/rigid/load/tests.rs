//! Newton's third law in a periodic tank without gravity. Only the body
//! can change the momentum of the water there.
use super::super::{FreeBody, MovingCutTank};
use crate::voxel_material::{
    ForceTorque, MaterialPair, PressureBackend, RigidWallVelocity, VoxelMaterialConfig,
    VoxelMaterialPhysics, VoxelMaterialState, moving_share,
};
use crate::{Axis, CollisionMesh, CutCellGeometry, GridGeometry, MeshPolicy, PressureSettings};

const CENTER: [f64; 3] = [0.4, 0.5, 0.5];

thread_local! {
    /// Momentum in kg m/s before and after transport, for each step.
    static STAGES: std::cell::RefCell<Vec<[f64; 3]>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Note the momentum of the water in a periodic tank with one body. Fluid
/// that does not move at the speed of its face has that of the wall.
pub fn observe(state: &VoxelMaterialState, velocity: &[Vec<f64>; 3], walls: &[RigidWallVelocity]) {
    let ([wall], true) = (walls, state.periodic_axes() == [true; 3]) else {
        return;
    };
    let grid = state.geometry();
    let [n, ..] = grid.counts();
    let half = |cell| 0.5 * state.wet_volume(cell) * state.density(cell).unwrap_or(0.);
    let mut total = [0.; 3];
    for cell in 0..grid.cell_len() {
        let p = [cell % n, cell / n % n, cell / (n * n)];
        for (d, axis) in Axis::ALL.into_iter().enumerate() {
            let mut q = p;
            q[d] = (p[d] + n - 1) % n;
            let still = wall.speed(d, grid.face_position(axis, p).unwrap()).unwrap();
            let speed = if state.face_active(axis, p) {
                let u = velocity[d][grid.face_unchecked(axis, p)];
                still + moving_share(&[state], axis, p) * (u - still)
            } else {
                still
            };
            total[d] += (half(cell) + half(grid.cell_unchecked(q))) * speed;
        }
    }
    STAGES.with_borrow_mut(|stages| stages.push(total));
}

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

fn tank(mesh: &CollisionMesh, n: u32) -> MovingCutTank {
    let grid = GridGeometry::new([n.into(); 3], [1. / f64::from(n); 3], [0.; 3]).unwrap();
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
        |g, limit| CutCellGeometry::from_fragmented_bodies(g, &[mesh], Default::default(), limit),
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
/// Water beside a blocked face moves with the wall.
fn momentum(tank: &MovingCutTank, wall: RigidWallVelocity) -> [f64; 3] {
    let state = tank.state();
    let grid = state.geometry();
    let cut = state.cut_cell_geometry().unwrap();
    let [n, ..] = grid.counts();
    let half = |cell| 0.5 * state.wet_volume(cell) * state.density(cell).unwrap_or(0.);
    let mut total = [0.; 3];
    for cell in 0..grid.cell_len() {
        let p = [cell % n, cell / n % n, cell / (n * n)];
        for (d, axis) in Axis::ALL.into_iter().enumerate() {
            let mut q = p;
            q[d] = (p[d] + n - 1) % n;
            let face = grid.face_unchecked(axis, p);
            let speed = if cut.open_areas(axis)[face] > 0. {
                state.velocity(axis)[face]
            } else {
                wall.speed(d, grid.face_position(axis, p).unwrap()).unwrap()
            };
            total[d] += (half(cell) + half(grid.cell_unchecked(q))) * speed;
        }
    }
    total
}

fn size(v: [f64; 3]) -> f64 {
    v.iter().map(|x| x * x).sum::<f64>().sqrt()
}

/// Relative error between the momentum gained and the reported impulse of
/// a body in steady motion, with both pressures and with the last one.
fn exchange_error(n: u32) -> [f64; 2] {
    let mut tank = tank(&body(), n);
    let mut pivot = CENTER;
    let start = momentum(&tank, wall(pivot));
    let mut total = [0.; 3];
    let mut last = [0.; 3];
    while tank.state().time() < 0.2 - 1e-9 {
        let limit = (0.2 / f64::from(n)).min(0.2 - tank.state().time());
        STAGES.take();
        let step = tank.step_up_to(limit, |_| wall(pivot), |_| false).unwrap();
        // The last pair belongs to the accepted attempt. Transport only
        // changes the momentum by the part that it reports.
        let stages = STAGES.take();
        let [before, after] = stages[stages.len() - 2..] else {
            unreachable!()
        };
        for d in 0..3 {
            let kept = step.transport.wall_momentum_kg_m_s[d];
            let error = after[d] - before[d] + kept;
            assert!(error.abs() < 1e-9, "{n} voxels, axis {d}: {error} kg m/s");
        }
        pivot[0] += step.dt;
        let load = tank.body_loads()[0];
        for d in 0..3 {
            total[d] += step.dt * load.total().force_n[d];
            last[d] += step.dt * load.pressure.force_n[d];
        }
    }
    let end = momentum(&tank, wall(pivot));
    let gain: [f64; 3] = std::array::from_fn(|d| end[d] - start[d]);
    assert!(size(gain) > 4., "{gain:?}");
    [total, last].map(|impulse| size(std::array::from_fn(|d| gain[d] + impulse[d])) / size(gain))
}

/// Change in the momentum of a coasting body and the water, relative to
/// the initial momentum of the body.
fn coasting_drift(n: u32) -> f64 {
    let mesh = body();
    let mut tank = tank(&mesh, n);
    let density = MaterialPair::water_air().liquid().density();
    let mut body = FreeBody::uniform(&mesh, density).unwrap();
    body.velocity_m_s = [1., 0., 0.];
    let total = |tank: &MovingCutTank, body: &FreeBody| -> [f64; 3] {
        let water = momentum(
            tank,
            RigidWallVelocity {
                translation_m_s: body.velocity_m_s,
                angular_velocity_rad_s: body.angular_velocity_rad_s,
                pivot_m: body.center_m,
            },
        );
        std::array::from_fn(|d| water[d] + body.mass_kg * body.velocity_m_s[d])
    };
    let start = total(&tank, &body);
    while tank.state().time() < 0.2 - 1e-9 {
        let limit = (0.2 / f64::from(n)).min(0.2 - tank.state().time());
        tank.step_free_body_up_to(limit, &mut body, |_, _| ForceTorque::default(), |_| false)
            .unwrap();
    }
    // The body turned over part of its speed to the water.
    assert!(body.velocity_m_s[0] < 0.85);
    let end = total(&tank, &body);
    size(std::array::from_fn(|d| end[d] - start[d])) / body.mass_kg
}

#[test]
fn the_water_gains_the_momentum_that_the_body_reports() {
    let [total, last] = exchange_error(16);
    assert!(total < 0.08, "{total}");
    // The end pressure alone misses a fifth of the exchange.
    assert!(last > 0.15, "{last}");
}

#[test]
fn a_coasting_body_and_the_water_keep_their_momentum() {
    let drift = coasting_drift(16);
    assert!(drift < 0.06, "{drift}");
}

#[test]
#[ignore = "several minutes in release mode"]
fn the_momentum_error_falls_on_finer_grids() {
    let errors = [16, 24, 32, 48, 64].map(|n| {
        let error = [exchange_error(n)[0], coasting_drift(n)];
        println!(
            "{n} voxels: exchange {:.4}, coasting {:.4}",
            error[0], error[1]
        );
        error
    });
    for error in 0..2 {
        assert!(errors[4][error] < 0.7 * errors[0][error], "{errors:?}");
    }
}
