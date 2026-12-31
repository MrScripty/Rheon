//! Loads on the outer walls of a tank against the weight of still water and
//! the balances of momentum and angular momentum.
use rheon::{
    Axis, CollisionMesh, GridGeometry, MeshPolicy, PressureSettings,
    voxel_material::{
        CrossingBodies, ForceTorque, Inflow, MaterialPair, MaterialProperties, MovingCutTank,
        NoSlipWalls, OpenFace, PressureBackend, RigidWallVelocity, StretchedGrid, TankWallLoad,
        VoxelMaterialConfig, VoxelMaterialPhysics,
    },
};

const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const G: f64 = 9.81;
const REST: RigidWallVelocity = RigidWallVelocity {
    pivot_m: [0.; 3],
    translation_m_s: [0.; 3],
    angular_velocity_rad_s: [0.; 3],
};

/// A box turned about Z.
fn body(center: [f64; 3], half: [f64; 3], angle: f64) -> CollisionMesh {
    let (s, c) = angle.sin_cos();
    let vertices = (0..8)
        .map(|i| {
            let [x, y, z] =
                std::array::from_fn(|d| if i >> d & 1 == 0 { -half[d] } else { half[d] });
            [
                center[0] + c * x - s * y,
                center[1] + s * x + c * y,
                center[2] + z,
            ]
        })
        .collect();
    let mut triangles = Vec::new();
    for [a, b, c, d] in [
        [0, 4, 6, 2],
        [1, 3, 7, 5],
        [0, 1, 5, 4],
        [2, 6, 7, 3],
        [0, 2, 3, 1],
        [4, 5, 7, 6],
    ] {
        triangles.extend([[a, b, c], [a, c, d]]);
    }
    CollisionMesh::new(vertices, triangles, MeshPolicy::TwoSidedSurface).unwrap()
}

fn config(gravity: [f64; 3]) -> VoxelMaterialConfig {
    VoxelMaterialConfig {
        gravity,
        pressure: PressureSettings {
            relative_residual: 1e-11,
            absolute_residual: 1e-13,
            divergence_limit: 1e-7,
            max_iterations: 2000,
        },
        memory_limit: 1 << 30,
    }
}

/// Moment about `at` instead of the origin.
fn moment(load: ForceTorque, at: [f64; 3]) -> [f64; 3] {
    let f = load.force_n;
    std::array::from_fn(|d| {
        let [a, b] = [(d + 1) % 3, (d + 2) % 3];
        load.torque_n_m[d] - (at[a] * f[b] - at[b] * f[a])
    })
}

fn sum(loads: impl Iterator<Item = ForceTorque>) -> ForceTorque {
    loads.fold(ForceTorque::default(), |mut total, load| {
        for d in 0..3 {
            total.force_n[d] += load.force_n[d];
            total.torque_n_m[d] += load.torque_n_m[d];
        }
        total
    })
}

#[test]
fn still_water_presses_on_the_walls_with_its_weight() {
    // The walls lie in wider voxels, and the origin lies outside of the tank.
    let domain = [[1.2, 2.8], [-0.5, 0.5], [3., 4.]];
    let core = [[1.7, 2.3], [-0.3, 0.3], [3.1, 3.9]];
    let grid = StretchedGrid::new(0.05, core, domain, 1.2).unwrap();
    // The surface lies between two layers.
    let surface = 3.6;
    let [nx, ny, _] = grid.counts();
    let water = (0..grid.cell_len())
        .map(|i| {
            let p = [i % nx, i / nx % ny, i / (nx * ny)];
            f64::from(u8::from(grid.cell_center_m(p).unwrap()[2] < surface))
        })
        .collect::<Vec<_>>();
    let half = [0.12, 0.08, 0.07];
    let mesh = body([2., 0., 3.4], half, 0.4);
    let mut tank = MovingCutTank::new_stretched(
        &grid,
        MaterialPair::water_air(),
        &water,
        config([0., 0., -G]),
        VoxelMaterialPhysics::default(),
        PressureBackend::Multigrid,
        CrossingBodies {
            meshes: &[&mesh],
            crossed: Default::default(),
        },
    )
    .unwrap();
    assert_eq!(*tank.wall_loads(), [[TankWallLoad::default(); 2]; 3]);
    for _ in 0..2 {
        tank.step(1e-3, REST, |_| false).unwrap();
    }
    let loads = tank.wall_loads();
    assert!(
        loads
            .iter()
            .flatten()
            .all(|l| l.friction == ForceTorque::default())
    );
    let [liquid, gas] = [
        tank.state().materials().liquid(),
        tank.state().materials().gas(),
    ]
    .map(|material| material.density());
    let [length, width] = [1.6, 1.];
    // A closed tank leaves a constant pressure open. Read it off the lid.
    let lid = loads[2][1].pressure.force_n[2] / (length * width);
    let air = gas * G * (4. - surface);
    let depth = surface - 3.;
    let close = |a: f64, b: f64, name: &str| {
        assert!(
            (a - b).abs() < 2e-3 * liquid * G * 0.2,
            "{name}: {a} and {b}"
        );
    };
    let floor = (lid + air + liquid * G * depth) * length * width;
    close(loads[2][0].pressure.force_n[2], -floor, "floor");
    for (d, across) in [(0, width), (1, length)] {
        let wet = depth * (lid + air + 0.5 * liquid * G * depth);
        let dry = (4. - surface) * (lid + 0.5 * air);
        let force = across * (wet + dry);
        // Moment about the foot of the wall.
        let lever = across
            * (0.5 * depth * depth * (lid + air)
                + liquid * G * depth.powi(3) / 6.
                + dry * 0.5 * (4. + surface - 6.)
                - gas * G * (4. - surface).powi(3) / 12.);
        for side in 0..2 {
            let sign = [-1., 1.][side];
            let load = loads[d][side].total();
            close(load.force_n[d], sign * force, "side");
            let mut foot = [2., 0., 3.];
            foot[d] = domain[d][side];
            let turn = moment(load, foot)[1 - d];
            close(turn, sign * [-1., 1.][1 - d] * lever, "moment");
        }
    }
    // Walls and body together carry the water, and so does the box in it.
    let total = sum(loads.iter().flatten().map(|l| l.total())).force_n[2]
        + tank.body_loads()[0].total().force_n[2];
    let inside = 8. * half[0] * half[1] * half[2];
    let weight = G * width * length * (liquid * depth + gas * (4. - surface)) - G * liquid * inside;
    close(-total, weight, "weight");
}

/// Momentum of the fluid, with the mass between the centres beside a face.
fn momentum(tank: &MovingCutTank) -> [f64; 3] {
    let state = tank.state();
    let grid = state.geometry();
    let n = grid.counts();
    let wet = state.cut_cell_geometry().unwrap().fluid_volumes();
    let half = |cell: usize| 0.5 * wet[cell] * state.density(cell).unwrap_or(0.);
    let mut total = [0.; 3];
    for cell in 0..grid.cell_len() {
        let p = [cell % n[0], cell / n[0] % n[1], cell / (n[0] * n[1])];
        for (d, axis) in AXES.into_iter().enumerate() {
            let u = state.velocity(axis);
            let mut above = p;
            above[d] += 1;
            total[d] += half(cell)
                * (u[grid.face_index(axis, p).unwrap()] + u[grid.face_index(axis, above).unwrap()]);
        }
    }
    total
}

/// Impulses of a collapsing column of water on walls, body and by gravity,
/// and the momentum that the fluid gains. Largest gap over largest impulse.
fn collapse(n: u32) -> f64 {
    let h = 1. / f64::from(n);
    let grid = GridGeometry::new([n.into(); 3], [h; 3], [0.; 3]).unwrap();
    let cells = n as usize;
    let water = (0..grid.cell_len())
        .map(|i| {
            let [x, z] = [i % cells, i / (cells * cells)];
            f64::from(u8::from(2 * x < cells && 4 * z < 3 * cells))
        })
        .collect::<Vec<_>>();
    let mut tank = MovingCutTank::new_with_fragmented_bodies(
        grid,
        MaterialPair::water_air(),
        &water,
        config([0., 0., -G]),
        VoxelMaterialPhysics::default(),
        PressureBackend::Multigrid,
        &[&body([0.7, 0.52, 0.3], [0.09, 0.2, 0.13], 0.)],
    )
    .unwrap();
    let mass = 0.5 * 0.75 * tank.state().materials().liquid().density();
    let mut before = momentum(&tank);
    let mut request = 0.004;
    let [mut gap, mut largest] = [0_f64; 2];
    let mut lost = [0.; 3];
    while tank.state().time() < 0.25 {
        let step = tank.step_up_to(request, |_| REST, |_| false).unwrap();
        request = step.next_dt(0.004);
        let after = momentum(&tank);
        let walls = sum(tank.wall_loads().iter().flatten().map(|l| l.total()));
        let load = tank.body_loads()[0].total();
        for d in 0..3 {
            let weight = if d == 2 { -G * mass } else { 0. };
            let force = weight - walls.force_n[d] - load.force_n[d];
            lost[d] += after[d] - before[d] - step.dt * force;
            gap = gap.max(lost[d].abs());
            largest = largest.max(after[d].abs());
        }
        before = after;
    }
    println!("{n}: gap {gap:.4} of {largest:.4} N s, {lost:?}");
    gap / largest
}

#[test]
fn a_collapsing_column_balances_the_loads_on_walls_and_body() {
    let [coarse, fine] = [12, 24].map(collapse);
    assert!(fine < 0.01, "{fine}");
    assert!(fine < 0.75 * coarse, "{coarse} {fine}");
}

#[test]
fn walls_hold_back_what_a_paddle_turns() {
    // Thick oil, so that the flow settles at once.
    let n = 12;
    let h = 1. / 12.;
    let grid = GridGeometry::new([n; 3], [h; 3], [-0.5; 3]).unwrap();
    let oil = MaterialPair::new(
        MaterialProperties::new(900., 900.).unwrap(),
        MaterialPair::water_air().gas(),
    );
    let mut angle = 0.;
    let omega = 2.;
    let mut tank = MovingCutTank::new_with_fragmented_bodies(
        grid.clone(),
        oil,
        &vec![1.; grid.cell_len()],
        config([0.; 3]),
        VoxelMaterialPhysics {
            no_slip_walls: NoSlipWalls([[true; 2]; 3]),
            ..Default::default()
        },
        PressureBackend::Multigrid,
        &[&body([0.; 3], [0.25, 0.1, 0.2], 0.3)],
    )
    .unwrap();
    let turning = RigidWallVelocity {
        angular_velocity_rad_s: [0., 0., omega],
        ..REST
    };
    let [mut driven, mut held, mut rubbed] = [0.; 3];
    while angle < 0.12 {
        let step = tank.step_up_to(0.01, |_| turning, |_| false).unwrap();
        angle += omega * step.dt;
        if angle > 0.1 {
            driven -= step.dt * tank.body_loads()[0].total().torque_n_m[2];
            let walls = tank.wall_loads().iter().flatten();
            held += step.dt * sum(walls.clone().map(|l| l.total())).torque_n_m[2];
            rubbed += step.dt * sum(walls.map(|l| l.friction)).torque_n_m[2];
        }
    }
    // Friction acts in the plane of its wall, which fixes its lever about Z.
    for (d, side, wall) in [(0, 0, -0.5), (0, 1, 0.5), (1, 0, 0.5), (1, 1, -0.5)] {
        let load = tank.wall_loads()[d][side].friction;
        let expected = wall * load.force_n[1 - d];
        assert!(expected > 0.);
        assert!((load.torque_n_m[2] - expected).abs() < 1e-9 * expected);
    }
    println!("paddle {driven:.4}, walls {held:.4}, of it friction {rubbed:.4} N m s");
    assert!(driven > 0. && rubbed > 0.);
    // Moving bodies lose some angular momentum on such a coarse grid.
    assert!((held - driven).abs() < 0.15 * driven, "{held} {driven}");
}

#[test]
fn open_sides_carry_no_load() {
    let n = [16, 12, 12];
    let h = 1. / 12.;
    let grid = GridGeometry::new(n, [h; 3], [0.; 3]).unwrap();
    let inflow = Inflow {
        liquid_fraction: 1.,
        temperature_kelvin: 293.15,
    };
    let mut physics = VoxelMaterialPhysics::default();
    physics.open_boundaries.0[0] = [
        Some(OpenFace::VelocityInlet {
            speed_m_s: 0.5,
            inflow,
        }),
        Some(OpenFace::Pressure {
            pressure_pa: 100.,
            inflow,
        }),
    ];
    let mut tank = MovingCutTank::new_with_fragmented_bodies(
        grid.clone(),
        MaterialPair::water_air(),
        &vec![1.; grid.cell_len()],
        config([0.; 3]),
        physics,
        PressureBackend::Multigrid,
        &[&body([0.6, 0.5, 0.45], [0.15, 0.12, 0.13], 0.3)],
    )
    .unwrap();
    for _ in 0..3 {
        tank.step(0.01, REST, |_| false).unwrap();
    }
    let loads = tank.wall_loads();
    assert_eq!(loads[0], [TankWallLoad::default(); 2]);
    let [low, high] = loads[2].map(|l| l.pressure.force_n);
    assert!(low[2] < 0. && high[2] > 0., "{low:?} {high:?}");
    assert_eq!([low[0], low[1], high[0], high[1]], [0.; 4]);
}
