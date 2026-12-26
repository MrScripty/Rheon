//! Several rigid bodies that feel each other through the fluid.
use rheon::{
    CollisionMesh, GridGeometry, MeshPolicy, PressureSettings,
    voxel_material::{
        ForceTorque, FreeBody, MaterialPair, MaterialProperties, MovingCutTank, PressureBackend,
        RigidWallVelocity, VoxelMaterialConfig, VoxelMaterialError, VoxelMaterialPhysics,
    },
};

const N: usize = 16;
const G: f64 = 9.81;

fn block(lo: [f64; 3], hi: [f64; 3]) -> CollisionMesh {
    let vertices = (0..8)
        .map(|i| std::array::from_fn(|d| if i >> d & 1 == 0 { lo[d] } else { hi[d] }))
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
    CollisionMesh::new(vertices, faces, MeshPolicy::TwoSidedSurface).unwrap()
}

fn tank(meshes: &[&CollisionMesh], materials: MaterialPair, gravity: f64) -> MovingCutTank {
    let grid = GridGeometry::new([N as u64; 3], [1. / N as f64; 3], [0.; 3]).unwrap();
    MovingCutTank::new_with_fragmented_bodies(
        grid.clone(),
        materials,
        &vec![1.; grid.cell_len()],
        VoxelMaterialConfig {
            gravity: [0., -gravity, 0.],
            pressure: PressureSettings {
                relative_residual: 1e-12,
                absolute_residual: 1e-15,
                divergence_limit: 1e-6,
                max_iterations: 2000,
            },
            memory_limit: 1 << 30,
        },
        VoxelMaterialPhysics::default(),
        PressureBackend::Multigrid,
        meshes,
    )
    .unwrap()
}

fn water() -> MaterialPair {
    let water = MaterialProperties::new(1000., 0.001).unwrap();
    MaterialPair::new(water, water)
}

fn driven(_: usize, _: f64) -> RigidWallVelocity {
    RigidWallVelocity::STATIONARY
}

/// A block and a thin plate, both off the grid planes.
fn pair() -> [CollisionMesh; 2] {
    [
        block([0.17, 0.29, 0.37], [0.41, 0.64, 0.71]),
        block([0.57, 0.21, 0.23], [0.6, 0.74, 0.82]),
    ]
}

/// Velocities of both bodies, linear and angular, after one component of the
/// load `component` acted on `pushed` for one short step from rest.
fn response(pushed: usize, component: usize) -> [[f64; 6]; 2] {
    let meshes = pair();
    let mut tank = tank(&[&meshes[0], &meshes[1]], water(), 0.);
    let mut bodies = [300., 2500.]
        .into_iter()
        .zip(&meshes)
        .map(|(density, mesh)| Some(FreeBody::uniform(mesh, density).unwrap()))
        .collect::<Vec<_>>();
    let push = |id: usize, _: &FreeBody, _: f64| {
        let load = |d: usize| f64::from(u8::from(id == pushed && d == component));
        ForceTorque {
            force_n: [0, 1, 2].map(load),
            torque_n_m: [3, 4, 5].map(load),
        }
    };
    tank.step_free_bodies_up_to(1e-3, &mut bodies, driven, push, |_| false)
        .unwrap();
    [0, 1].map(|i| {
        let body = bodies[i].unwrap();
        let [a, b, c] = body.velocity_m_s;
        let [d, e, f] = body.angular_velocity_rad_s;
        [a, b, c, d, e, f]
    })
}

#[test]
fn bodies_push_each_other_alike_through_the_fluid() {
    // The added mass of both bodies together is a symmetric matrix.
    let first = [0, 1, 5].map(|component| (component, response(0, component)));
    let second = [0, 2, 5].map(|component| (component, response(1, component)));
    let mut largest = 0f64;
    for (a, pushed_a) in &first {
        // A body always gives way to its own load.
        assert!(pushed_a[0][*a] > 0.);
        for (b, pushed_b) in &second {
            let [x, y] = [pushed_a[1][*b], pushed_b[0][*a]];
            let own = (pushed_a[0][*a] * pushed_b[1][*b]).sqrt();
            eprintln!("{a} {b}: {x:.6e} {y:.6e}, own {own:.3e}");
            assert!((x - y).abs() < 1e-8 * own, "{a} {b}: {x} {y}");
            largest = largest.max(x.abs() / own);
        }
    }
    assert!(largest > 0.05, "the bodies hardly feel each other");
}

#[test]
fn one_free_body_moves_as_before() {
    let mesh = &pair()[0];
    let push = ForceTorque {
        force_n: [30., 5., 0.],
        torque_n_m: [0., 0., 1.],
    };
    let start = FreeBody::uniform(mesh, 400.).unwrap();
    let mut alone = start;
    let mut single = tank(&[mesh], water(), G);
    let mut listed = [Some(start)];
    let mut several = tank(&[mesh], water(), G);
    for _ in 0..4 {
        let step = single
            .step_free_body_up_to(0.004, &mut alone, |_, _| push, |_| false)
            .unwrap();
        assert_eq!(step.adjustment_m, [0.; 3]);
        several
            .step_free_bodies_up_to(0.004, &mut listed, driven, |_, _, _| push, |_| false)
            .unwrap();
        assert_eq!(listed[0], Some(alone));
    }
    assert_eq!(single.body_loads(), several.body_loads());
}

#[test]
fn floating_blocks_rest_beside_a_post() {
    // Densities of water and air follow from the pair. Both blocks start at
    // their draft, so nothing should move.
    let materials = MaterialPair::water_air();
    let [water, air] = [materials.liquid().density(), materials.gas().density()];
    let level = 0.53;
    let meshes = [
        block([0.12, 0.43, 0.13], [0.36, 0.61, 0.42]),
        block([0.62, 0.38, 0.57], [0.87, 0.57, 0.84]),
        block([0.47, 0.13, 0.19], [0.54, 0.88, 0.31]),
    ];
    let mut tank = tank(&[&meshes[0], &meshes[1], &meshes[2]], materials, G);
    tank.initialize_liquid_half_space([0., 1., 0.], level)
        .unwrap();
    let afloat = |mesh: &CollisionMesh, [low, high]: [f64; 2]| {
        let wet = (level - low) / (high - low);
        Some(FreeBody::uniform(mesh, wet * water + (1. - wet) * air).unwrap())
    };
    let mut bodies = [
        afloat(&meshes[0], [0.43, 0.61]),
        afloat(&meshes[1], [0.38, 0.57]),
        None,
    ];
    let start = bodies;
    for _ in 0..10 {
        tank.step_free_bodies_up_to(
            0.005,
            &mut bodies,
            driven,
            |_, _, _| ForceTorque::default(),
            |_| false,
        )
        .unwrap();
    }
    assert!(bodies[2].is_none());
    for (body, start) in bodies.iter().flatten().zip(start.iter().flatten()) {
        let moved = (body.center_m[1] - start.center_m[1]).abs();
        let speed = body.velocity_m_s.iter().fold(0f64, |m, v| m.max(v.abs()));
        eprintln!("moved {moved:.2e} m, {speed:.2e} m/s");
        // A free fall would have reached 0.5 m/s by now.
        assert!(speed < 1e-3 && moved < 1e-4);
    }
    // The tank reports the weight of each block as its lift.
    for (load, body) in tank.body_loads().iter().zip(bodies.iter().flatten()) {
        let lift = load.total().force_n[1];
        assert!((lift / (body.mass_kg * G) - 1.).abs() < 0.01, "{lift}");
    }
}

#[test]
fn a_driven_block_moves_a_free_one() {
    let meshes = pair();
    let mut tank = tank(&[&meshes[0], &meshes[1]], water(), 0.);
    let mut bodies = [None, Some(FreeBody::uniform(&meshes[1], 1000.).unwrap())];
    let push = |_: usize, _: f64| RigidWallVelocity {
        translation_m_s: [0.2, 0., 0.],
        ..RigidWallVelocity::STATIONARY
    };
    let rest = |_: usize, _: &FreeBody, _: f64| ForceTorque::default();
    for _ in 0..5 {
        tank.step_free_bodies_up_to(0.01, &mut bodies, push, rest, |_| false)
            .unwrap();
    }
    let speed = bodies[1].unwrap().velocity_m_s[0];
    eprintln!("free block at {speed:.4} m/s");
    assert!(speed > 0.01 && speed < 0.2);
}

#[test]
fn every_body_needs_an_entry() {
    let meshes = pair();
    let mut tank = tank(&[&meshes[0], &meshes[1]], water(), 0.);
    let mut bodies = [Some(FreeBody::uniform(&meshes[0], 1000.).unwrap())];
    let rest = |_: usize, _: &FreeBody, _: f64| ForceTorque::default();
    let result = tank.step_free_bodies_up_to(0.01, &mut bodies, driven, rest, |_| false);
    assert!(matches!(
        result,
        Err(VoxelMaterialError::InvalidSolidMotion)
    ));
}
