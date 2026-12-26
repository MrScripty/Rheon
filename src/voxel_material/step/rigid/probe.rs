//! Temporary: momentum budget by stage.
#![allow(clippy::all, missing_docs)]
use super::MovingCutTank;
use crate::voxel_material::{
    MaterialPair, PressureBackend, RigidWallVelocity, VoxelMaterialConfig,
    VoxelMaterialPhysics, VoxelMaterialState as State,
};
use crate::{Axis, CollisionMesh, CutCellGeometry, GridGeometry, MeshPolicy, PressureSettings};
use std::sync::Mutex;

pub static LOG: Mutex<Vec<[[f64; 3]; 3]>> = Mutex::new(Vec::new());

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


/// Full mass with blocked faces at the wall speed, carried mass with the rest
/// at the wall speed, and carried mass alone.
pub fn momentum(state: &State, velocity: &[Vec<f64>; 3], wall: RigidWallVelocity) -> [[f64; 3]; 3] {
    let grid = state.geometry();
    let cut = state.cut_cell_geometry().unwrap();
    let [n, ..] = grid.counts();
    let rho = 0.5 * state.materials().liquid().density();
    let mut total = [[0.; 3]; 3];
    for cell in 0..grid.cell_len() {
        let p = [cell % n, cell / n % n, cell / (n * n)];
        for (d, axis) in Axis::ALL.into_iter().enumerate() {
            let mut q = p;
            q[d] = (p[d] + n - 1) % n;
            let face = grid.face_unchecked(axis, p);
            let still = wall.speed(d, grid.face_position(axis, p).unwrap()).unwrap();
            let area = cut.open_areas(axis)[face];
            let u = if area > 0. { velocity[d][face] } else { still };
            let mass = rho * (state.wet_volume(cell) + state.wet_volume(grid.cell_unchecked(q)));
            let carried = mass.min(2. * rho * area * grid.spacing()[d]);
            total[0][d] += mass * u;
            total[1][d] += carried * u + (mass - carried) * still;
            total[2][d] += carried * u;
        }
    }
    total
}

pub fn log(state: &State, velocity: &[Vec<f64>; 3], wall: RigidWallVelocity) {
    LOG.lock().unwrap().push(momentum(state, velocity, wall));
}

pub fn run(n: u32, courant: f64) {
    let mut tank = tank(&body(), n);
    let mut pivot = CENTER;
    // By stage, functional and direction.
    let mut gains = [[[0.; 3]; 3]; 4];
    let mut loads = [[0.; 3]; 4];
    let mut kept = [0.; 3];
    let mut steps = 0;
    while tank.state().time() < 0.2 - 1e-9 {
        let limit = (courant / f64::from(n)).min(0.2 - tank.state().time());
        LOG.lock().unwrap().clear();
        let step = tank.step_up_to(limit, |_| wall(pivot), |_| false).unwrap();
        steps += 1;
        pivot[0] += step.dt;
        let log = LOG.lock().unwrap();
        let log = &log[log.len() - 5..];
        let load = tank.body_loads()[0];
        let parts = [Some(load.transport_pressure), None, Some(load.viscosity), Some(load.pressure)];
        for s in 0..4 {
            for d in 0..3 {
                for f in 0..3 {
                    gains[s][f][d] += log[s + 1][f][d] - log[s][f][d];
                }
                loads[s][d] += parts[s].map_or(0., |l| step.dt * l.force_n[d]);
            }
        }
        for d in 0..3 { kept[d] += step.transport.wall_momentum_kg_m_s[d]; }
    }
    println!("== {n} voxels, {steps} steps, courant {courant}, kept by the wall {kept:?}");
    let show = |v: [f64; 3]| format!("{:8.4} {:8.4} {:8.4}", v[0], v[1], v[2]);
    let mut sum = [[0.; 3]; 3];
    let mut push = [0.; 3];
    for (s, name) in ["sweep pressure", "transport", "friction", "end pressure"].iter().enumerate() {
        println!("{name:15} load {} | miss full {} | rest at wall {} | carried {}", show(loads[s]),
            show(std::array::from_fn(|d| gains[s][0][d] + loads[s][d])),
            show(std::array::from_fn(|d| gains[s][1][d] + loads[s][d])),
            show(std::array::from_fn(|d| gains[s][2][d] + loads[s][d])));
        for d in 0..3 { push[d] += loads[s][d]; for f in 0..3 { sum[f][d] += gains[s][f][d]; } }
    }
    let size = |v: [f64; 3]| v.iter().map(|x| x * x).sum::<f64>().sqrt();
    for (f, name) in ["full", "rest at wall", "carried"].iter().enumerate() {
        let miss: [f64; 3] = std::array::from_fn(|d| sum[f][d] + push[d]);
        println!("total {name:14} gain {} miss {} = {:.2}%", show(sum[f]), show(miss), 100. * size(miss) / size(sum[f]));
    }
}
