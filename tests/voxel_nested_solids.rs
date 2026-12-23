//! Moving solids inside one another.
use rheon::{
    CollisionMesh, CutCellError, GridGeometry, MeshPolicy, PressureSettings,
    voxel_material::{
        MaterialPair, MovingCutTank, PressureBackend, RigidWallVelocity, VoxelMaterialConfig,
        VoxelMaterialError, VoxelMaterialPhysics,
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

/// A box with an opening of the inner size through its top.
fn cup(lo: [f64; 3], hi: [f64; 3], inner: [[f64; 3]; 2]) -> CollisionMesh {
    let [a, mut b] = inner;
    b[1] = hi[1];
    let vertices = corners(lo, hi).chain(corners(a, b)).collect();
    let mut faces = Vec::new();
    for (i, side) in SIDES.into_iter().enumerate() {
        if i == 3 {
            continue;
        }
        faces.extend(side);
        // The cavity shows its walls to the inside.
        faces.extend(side.map(|[p, q, r]| [p + 8, r + 8, q + 8]));
    }
    // The rim between the upper edges of both boxes.
    let ring = [2, 6, 7, 3];
    for i in 0..4 {
        let (p, q) = (ring[i], ring[(i + 1) % 4]);
        faces.extend([[p, q, q + 8], [p, q + 8, p + 8]]);
    }
    mesh(vertices, faces)
}

fn tank(n: u64, bodies: &[&CollisionMesh]) -> MovingCutTank {
    tank_with(n, bodies, |_| true).unwrap()
}

fn tank_with(
    n: u64,
    bodies: &[&CollisionMesh],
    wet: impl Fn([f64; 3]) -> bool,
) -> Result<MovingCutTank, VoxelMaterialError> {
    let grid = GridGeometry::new([n; 3], [1. / n as f64; 3], [0.; 3]).unwrap();
    let m = n as usize;
    let water: Vec<_> = (0..grid.cell_len())
        .map(|id| [id % m, id / m % m, id / (m * m)])
        .map(|p| p.map(|i| (i as f64 + 0.5) / n as f64))
        .map(|x| f64::from(u8::from(wet(x))))
        .collect();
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
}

fn near(a: [f64; 3], b: [f64; 3], tolerance: f64) {
    for d in 0..3 {
        assert!((a[d] - b[d]).abs() <= tolerance, "{a:?} {b:?}");
    }
}

#[test]
fn a_block_inside_a_cup_and_the_cup_each_feel_their_own_buoyancy() {
    let outer = [[0.137, 0.112, 0.121], [0.871, 0.763, 0.852]];
    let inner = [[0.221, 0.203, 0.214], [0.787, 0., 0.768]];
    let cup = cup(outer[0], outer[1], inner);
    let (lo, hi) = ([0.391, 0.417, 0.383], [0.612, 0.902, 0.604]);
    let block = block(lo, hi);
    let mut tank = tank(16, &[&cup, &block]);
    let motion = |_| RigidWallVelocity {
        pivot_m: [0.4, 0.3, 0.6],
        ..RigidWallVelocity::STATIONARY
    };
    let walls = [0, 1].map(motion);
    tank.step_bodies(0.01, &walls, |_| false).unwrap();
    let volume = |[a, b]: [[f64; 3]; 2]| (0..3).map(|d| b[d] - a[d]).product::<f64>();
    let cavity = volume([inner[0], [inner[1][0], outer[1][1], inner[1][2]]]);
    let expected = [volume(outer) - cavity, volume([lo, hi])];
    let water = MaterialPair::water_air().liquid().density();
    let loads = tank.body_loads();
    assert_eq!(loads.len(), 2);
    for (load, volume) in loads.iter().zip(expected) {
        let lift = water * GRAVITY * volume;
        near(load.total().force_n, [0., lift, 0.], 1e-6 * lift);
        assert_eq!(load.power_w(), 0.);
    }
    // The lift acts at the centre of the block.
    let arm: [f64; 3] = std::array::from_fn(|d| 0.5 * (lo[d] + hi[d]) - walls[1].pivot_m[d]);
    let lift = water * GRAVITY * expected[1];
    let torque = [-arm[2] * lift, 0., arm[0] * lift];
    near(loads[1].total().torque_n_m, torque, 1e-4 * lift);
}

/// Half-filled cup with a paddle that swings about a vertical axis.
fn stir(steps: usize) -> MovingCutTank {
    let cup = cup(
        [0.112, 0.112, 0.112],
        [0.888, 0.812, 0.888],
        [[0.193, 0.193, 0.193], [0.807, 0., 0.807]],
    );
    let paddle = block([0.331, 0.352, 0.457], [0.669, 0.901, 0.543]);
    let mut tank = tank_with(16, &[&cup, &paddle], |[x, y, z]| {
        [x, z].iter().all(|v| (0.15..0.85).contains(v)) && (0.15..0.5).contains(&y)
    })
    .unwrap();
    for step in 0..steps {
        let speed = 2. * (step as f64 / 6.).min(1.);
        tank.step_bodies_up_to(
            0.01,
            |id, _| RigidWallVelocity {
                translation_m_s: [0.; 3],
                angular_velocity_rad_s: [0., if id == 1 { speed } else { 0. }, 0.],
                pivot_m: [0.5, 0., 0.5],
            },
            |_| false,
        )
        .unwrap();
    }
    tank
}

#[test]
fn a_paddle_stirs_the_water_in_a_cup_and_spills_none() {
    let tank = stir(12);
    let report = tank.last_report().unwrap();
    assert!(report.cumulative_phase_errors_m3[0] < 1e-14);
    let state = tank.state();
    let volumes = state.cut_cell_geometry().unwrap().fluid_volumes();
    let mut outside = 0.;
    for (id, &f) in state.liquid_fraction().iter().enumerate() {
        let [x, _, z] = [id % 16, id / 16 % 16, id / 256].map(|i| (i as f64 + 0.5) / 16.);
        if [x, z].iter().any(|v| !(0.112..0.888).contains(v)) {
            outside += f * volumes[id];
        }
    }
    assert_eq!(outside, 0.);
    // The paddle works on the water. The cup stands still.
    assert!(tank.body_loads()[1].power_w() != 0.);
    assert_eq!(tank.body_loads()[0].power_w(), 0.);
}

#[test]
fn a_paddle_within_a_voxel_of_the_cup_is_rejected() {
    let inner = [[0.193, 0.193, 0.193], [0.807, 0., 0.807]];
    let cup = cup([0.112, 0.112, 0.112], [0.888, 0.812, 0.888], inner);
    let build = |reach: f64| {
        let paddle = block([0.331, 0.352, 0.457], [reach, 0.901, 0.543]);
        tank_with(16, &[&cup, &paddle], |_| true)
    };
    assert!(build(0.669).is_ok());
    let error = build(0.78).err();
    assert!(
        matches!(
            error,
            Some(VoxelMaterialError::MovingGeometry(
                CutCellError::BodyClearance
            ))
        ),
        "{error:?}"
    );
}

#[cfg(feature = "parallel")]
#[test]
fn stirring_does_not_depend_on_the_number_of_threads() {
    let run = |threads| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
            .install(|| {
                let tank = stir(8);
                let state = tank.state();
                let fields = [
                    state.liquid_fraction().to_vec(),
                    state.pressure().unwrap().to_vec(),
                    state.velocity(rheon::Axis::X).to_vec(),
                ];
                (fields, tank.body_loads().to_vec())
            })
    };
    let one = run(1);
    assert!(one == run(5));
}
