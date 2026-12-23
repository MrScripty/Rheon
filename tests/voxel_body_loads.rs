//! Forces of the fluid on every moving body in a tank.
use rheon::{
    CollisionMesh, GridGeometry, MeshPolicy, PressureSettings,
    voxel_material::{
        ForceTorque, FreeBody, MaterialPair, MovingCutTank, PressureBackend, RigidWallVelocity,
        VoxelMaterialConfig, VoxelMaterialPhysics,
    },
};

const GRAVITY: f64 = 9.81;

fn corners(lo: [f64; 3], hi: [f64; 3]) -> impl Iterator<Item = [f64; 3]> {
    (0..8).map(move |i| std::array::from_fn(|d| if i >> d & 1 == 0 { lo[d] } else { hi[d] }))
}

/// Two triangles per side, outward. Sides follow -x, +x, -y, +y, -z, +z.
const SIDES: [[[usize; 3]; 2]; 6] = [
    [[0, 4, 6], [0, 6, 2]],
    [[1, 3, 7], [1, 7, 5]],
    [[0, 1, 5], [0, 5, 4]],
    [[2, 6, 7], [2, 7, 3]],
    [[0, 2, 3], [0, 3, 1]],
    [[4, 5, 7], [4, 7, 6]],
];

fn mesh(vertices: Vec<[f64; 3]>, faces: Vec<[usize; 3]>) -> CollisionMesh {
    CollisionMesh::new(vertices, faces, MeshPolicy::TwoSidedSurface).unwrap()
}

fn block(lo: [f64; 3], hi: [f64; 3]) -> CollisionMesh {
    mesh(corners(lo, hi).collect(), SIDES.concat())
}

fn tank(n: u64, bodies: &[&CollisionMesh]) -> MovingCutTank {
    let grid = GridGeometry::new([n; 3], [1. / n as f64; 3], [0.; 3]).unwrap();
    let water = vec![1.; grid.cell_len()];
    MovingCutTank::new_with_fragmented_bodies(
        grid,
        MaterialPair::water_air(),
        &water,
        VoxelMaterialConfig {
            gravity: [0., -GRAVITY, 0.],
            pressure: PressureSettings {
                relative_residual: 1e-11,
                absolute_residual: 1e-14,
                divergence_limit: 1e-7,
                max_iterations: 2000,
            },
            memory_limit: 1 << 30,
        },
        VoxelMaterialPhysics::default(),
        PressureBackend::Multigrid,
        bodies,
    )
    .unwrap()
}

fn near(a: [f64; 3], b: [f64; 3], tolerance: f64) {
    for d in 0..3 {
        assert!((a[d] - b[d]).abs() <= tolerance, "{a:?} {b:?}");
    }
}

#[test]
fn two_blocks_each_feel_their_own_buoyancy() {
    let bounds = [
        [[0.137, 0.212, 0.221], [0.371, 0.763, 0.752]],
        [[0.591, 0.417, 0.383], [0.812, 0.702, 0.604]],
    ];
    let meshes = bounds.map(|[lo, hi]| block(lo, hi));
    let mut tank = tank(16, &[&meshes[0], &meshes[1]]);
    let walls = [RigidWallVelocity {
        pivot_m: [0.4, 0.3, 0.6],
        ..RigidWallVelocity::STATIONARY
    }; 2];
    tank.step_bodies(0.01, &walls, |_| false).unwrap();
    let water = MaterialPair::water_air().liquid().density();
    let loads = tank.body_loads();
    assert_eq!(loads.len(), 2);
    for (load, [lo, hi]) in loads.iter().zip(bounds) {
        let volume: f64 = (0..3).map(|d| hi[d] - lo[d]).product();
        let lift = water * GRAVITY * volume;
        near(load.total().force_n, [0., lift, 0.], 1e-6 * lift);
        // The lift acts at the centre of the block.
        let arm: [f64; 3] = std::array::from_fn(|d| 0.5 * (lo[d] + hi[d]) - walls[0].pivot_m[d]);
        let torque = [-arm[2] * lift, 0., arm[0] * lift];
        near(load.total().torque_n_m, torque, 1e-4 * lift);
        assert_eq!(load.power_w(), 0.);
    }
}

#[test]
fn a_free_body_reports_the_load_that_moves_it() {
    let mesh = block([0.31, 0.34, 0.29], [0.72, 0.58, 0.66]);
    let mut tank = tank(16, &[&mesh]);
    let mut body = FreeBody::uniform(&mesh, 500.).unwrap();
    body.angular_velocity_rad_s = [0.3, 0.1, -0.2];
    for _ in 0..3 {
        let step = tank
            .step_free_body_up_to(0.01, &mut body, |_, _| ForceTorque::default(), |_| false)
            .unwrap();
        let &[load] = tank.body_loads() else {
            panic!("one body");
        };
        for (a, b) in [
            (load.transport_pressure, step.transport_pressure),
            (load.pressure, step.pressure),
            (load.hydrostatic, step.hydrostatic),
            (load.viscosity, step.viscosity),
        ] {
            let size = |v: [f64; 3]| v.iter().fold(1e-9_f64, |m, x| m.max(x.abs()));
            near(a.force_n, b.force_n, 1e-9 * size(b.force_n));
            near(
                a.torque_n_m,
                b.torque_n_m,
                1e-9 * size(b.torque_n_m).max(1e-3),
            );
        }
        near(load.motion.translation_m_s, body.velocity_m_s, 0.);
        near(load.motion.pivot_m, body.center_m, 1e-15);
    }
}

#[test]
fn a_paddle_needs_power_to_spin_up_the_water() {
    let paddle = block([0.231, 0.352, 0.457], [0.769, 0.701, 0.543]);
    let mut tank = tank(16, &[&paddle]);
    let mut work = 0.;
    for step in 0..12 {
        let speed = 2. * (f64::from(step + 1) / 6.).min(1.);
        let r = tank
            .step_bodies_up_to(
                0.01,
                |_, _| RigidWallVelocity {
                    translation_m_s: [0.; 3],
                    angular_velocity_rad_s: [0., speed, 0.],
                    pivot_m: [0.5, 0., 0.5],
                },
                |_| false,
            )
            .unwrap();
        let load = tank.body_loads()[0];
        if step < 6 {
            // The water resists while the paddle gains speed.
            assert!(load.total().torque_n_m[1] < 0.);
        }
        work -= load.power_w() * r.dt;
    }
    assert!(work > 0., "{work}");
}
