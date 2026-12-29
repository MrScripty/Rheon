//! Solids that pass through outer walls of the tank.
use super::*;
use rheon::voxel_material::CrossingBodies;

const AIR: Inflow = Inflow {
    liquid_fraction: 0.,
    temperature_kelvin: 293.15,
};

/// A box with corners in metres.
fn block(lo: [f64; 3], hi: [f64; 3]) -> CollisionMesh {
    box_mesh(lo.map(|x| x / H), hi.map(|x| x / H))
}

fn tank(
    grid: &GridGeometry,
    initial: &[f64],
    physics: Physics<'_>,
    meshes: &[&CollisionMesh],
    crossed: [[bool; 2]; 3],
) -> Result<MovingCutTank, Error> {
    let bodies = CrossingBodies { meshes, crossed };
    MovingCutTank::new_with_crossing_bodies(
        grid.clone(),
        MaterialPair::water_air(),
        initial,
        config(),
        physics,
        PressureBackend::Multigrid,
        bodies,
    )
}

fn open(axis: usize) -> Physics<'static> {
    let mut physics = Physics::default();
    physics.open_boundaries.0[axis][1] = Some(OpenFace::Pressure {
        pressure_pa: 0.,
        inflow: AIR,
    });
    physics
}

fn check_overlap(tank: &MovingCutTank, lo: [f64; 3], hi: [f64; 3]) {
    let state = tank.state();
    let volumes = state.cut_cell_geometry().unwrap().fluid_volumes();
    for (i, v) in volumes.iter().enumerate() {
        let solid: f64 = (0..3)
            .map(|d| {
                let x = (i / [1, 8, 64][d] % 8) as f64 * H;
                (hi[d].min(x + H) - lo[d].max(x)).max(0.)
            })
            .product();
        assert!((v - (H.powi(3) - solid)).abs() < 1e-14, "cell {i}");
    }
}

#[test]
fn a_box_in_two_walls_keeps_its_exact_overlap() {
    // It covers the edge between both walls, and reaches the floor.
    let (mut lo, mut hi) = ([-0.31, 0.3, 0.2], [0.41, 0.56, 1.37]);
    let mesh = block(lo, hi);
    let crossed = [[true, false], [true, false], [false, true]];
    let speed = [0.2, 0.13, -0.17];
    let mut tank = tank(&grid(), &[1.; 512], open(0), &[&mesh], crossed).unwrap();
    check_overlap(&tank, lo, hi);
    for dt in [0.01, 0.2, 0.15] {
        let motion = RigidWallVelocity {
            translation_m_s: speed,
            ..REST
        };
        tank.step(dt, motion, |_| false).unwrap();
        for d in 0..3 {
            lo[d] += speed[d] * dt;
            hi[d] += speed[d] * dt;
        }
        check_overlap(&tank, lo, hi);
    }
}

#[test]
fn a_rod_in_the_lid_displaces_its_own_volume() {
    let rod = block([0.3, 0.57, 0.35], [0.52, 1.6, 0.6]);
    let crossed = [[false; 2], [false, true], [false; 2]];
    let mut tank = tank(&grid(), &[1.; 512], open(0), &[&rod], crossed).unwrap();
    let wet = |tank: &MovingCutTank| -> f64 {
        let cut = tank.state().cut_cell_geometry().unwrap();
        cut.fluid_volumes().iter().sum()
    };
    let before = wet(&tank);
    let motion = RigidWallVelocity {
        translation_m_s: [0., -0.4, 0.],
        ..REST
    };
    for _ in 0..6 {
        tank.step(0.05, motion, |_| false).unwrap();
        // The water leaves through the open side at the same rate.
        let u = tank.state().velocity(Axis::X);
        let out: f64 = (0..64).map(|i| u[8 + 9 * i] * H * H).sum();
        assert!((out - 0.22 * 0.25 * 0.4).abs() < 1e-9, "{out}");
    }
    let change = before - wet(&tank);
    assert!((change - 0.22 * 0.25 * 0.4 * 0.3).abs() < 1e-13);
}

/// A triangular prism along z that points down.
fn wedge(width: [f64; 2]) -> CollisionMesh {
    let points = [[0.5, 0.42], [0.83, 0.71], [0.17, 0.71]];
    let vertices = width
        .iter()
        .flat_map(|&z| points.map(|[x, y]| [x, y, z]))
        .collect();
    let faces = vec![
        [0, 2, 1],
        [3, 4, 5],
        [0, 1, 4],
        [0, 4, 3],
        [1, 2, 5],
        [1, 5, 4],
        [2, 0, 3],
        [2, 3, 5],
    ];
    CollisionMesh::new(vertices, faces, MeshPolicy::TwoSidedSurface).unwrap()
}

#[test]
fn a_wedge_between_two_walls_moves_every_layer_alike() {
    const N: usize = 16;
    let h = 1. / N as f64;
    let run = |layers: usize| {
        let grid = GridGeometry::new([N as u64, N as u64, layers as u64], [h; 3], [0.; 3]).unwrap();
        let initial = (0..grid.cell_len())
            .map(|i| f64::from(u8::from(i / N % N < 7)))
            .collect::<Vec<_>>();
        let depth = layers as f64 * h;
        let mesh = wedge([-0.3, depth + 0.4]);
        let crossed = [[false; 2], [false; 2], [true; 2]];
        let physics = Physics::default();
        let mut tank = tank(&grid, &initial, physics, &[&mesh], crossed).unwrap();
        for _ in 0..12 {
            // Turn the wedge and push it into the water. At some speeds
            // the fit of the water surface at the tip switches between two
            // orientations, and not in all layers at once.
            let motion = RigidWallVelocity {
                pivot_m: [0.5, 0.5, 0.],
                translation_m_s: [0.05, -0.3, 0.],
                angular_velocity_rad_s: [0., 0., 0.7],
            };
            tank.step_up_to(0.02, |_| motion, |_| false).unwrap();
        }
        let force = tank.body_loads()[0].total().force_n;
        // Next to an end wall the fit of the water surface and the samples
        // of the wall friction have fewer neighbours, which changes speeds
        // by up to 3.5e-4 m/s.
        let state = tank.state();
        let [u, v, w] = AXES.map(|a| state.velocity(a).to_vec());
        for (field, row) in [(&u, (N + 1) * N), (&v, N * (N + 1))] {
            for layer in field.chunks(row) {
                for (a, b) in layer.iter().zip(field.iter()) {
                    assert!((a - b).abs() < 1e-3, "{a} {b}");
                }
            }
        }
        assert!(w.iter().all(|w| w.abs() < 1e-3));
        let wet = state.liquid_fraction()[..N * N].to_vec();
        (u[..(N + 1) * N].to_vec(), wet, force.map(|f| f / depth))
    };
    let (u, wet, force) = run(4);
    let (u2, wet2, force2) = run(6);
    assert!(force[1] > 1., "{force:?}");
    assert!(u.iter().fold(0f64, |m, v| m.max(v.abs())) > 0.2);
    for (a, b) in u.iter().zip(&u2).chain(wet.iter().zip(&wet2)) {
        assert!((a - b).abs() < 1e-3, "{a} {b}");
    }
    for d in 0..3 {
        let error = (force[d] - force2[d]).abs();
        assert!(error < 1e-3 * force[1], "{force:?} {force2:?}");
    }
}

#[test]
fn two_shafts_through_different_walls_move_on_their_own() {
    let a = block([0.2, 0.6, 0.3], [0.33, 1.9, 0.45]);
    let b = block([-0.7, 0.15, 0.55], [0.6, 0.27, 0.7]);
    let crossed = [[true, false], [false, true], [false; 2]];
    let mut tank = tank(&grid(), &[1.; 512], open(0), &[&a, &b], crossed).unwrap();
    for _ in 0..4 {
        let step = tank.step_bodies_up_to(
            0.05,
            |body, _| RigidWallVelocity {
                translation_m_s: [[0., -0.3, 0.], [-0.2, 0., 0.]][body],
                ..REST
            },
            |_| false,
        );
        assert_eq!(step.unwrap().retries, 0);
    }
    let u = tank.state().velocity(Axis::X);
    let out: f64 = (0..64).map(|i| u[8 + 9 * i] * H * H).sum();
    assert!((out - (0.13 * 0.15 * 0.3 - 0.12 * 0.15 * 0.2)).abs() < 1e-9);
}

#[test]
fn only_a_closed_wall_that_was_named_can_be_crossed() {
    let rod = block([0.3, 0.57, 0.35], [0.52, 1.6, 0.6]);
    let clearance = Error::MovingGeometry(rheon::CutCellError::ExteriorClearance);
    let physics = Physics::default();
    let lid = [[false; 2], [false, true], [false; 2]];
    let other = [[true; 2], [true, false], [true; 2]];
    let result = tank(&grid(), &[1.; 512], physics, &[&rod], other);
    assert_eq!(result.err(), Some(clearance.clone()));
    let result = tank(&grid(), &[1.; 512], open(1), &[&rod], lid);
    assert_eq!(result.err(), Some(Error::UnsupportedCutCellPhysics));
    // Nothing can make room for a rod that enters a full, closed tank.
    let mut tank = tank(&grid(), &[1.; 512], physics, &[&rod], lid).unwrap();
    let motion = RigidWallVelocity {
        translation_m_s: [0., -0.4, 0.],
        ..REST
    };
    assert!(tank.step(0.05, motion, |_| false).is_err());
}

/// Largest speed along the plate in the water that was at rest.
fn speed_behind_a_plate(width: f64, side: f64) -> f64 {
    // The plate fills the section and moves along x with all the water.
    let start = if side > 0. { 2.52 } else { 5.48 - width };
    let mesh = block([start * H, -0.5, -0.5], [(start + width) * H, 1.5, 1.5]);
    let crossed = [[false; 2], [true; 2], [true; 2]];
    let mut physics = Physics::default();
    for face in &mut physics.open_boundaries.0[0] {
        *face = Some(OpenFace::Pressure {
            pressure_pa: 0.,
            inflow: Inflow {
                liquid_fraction: 1.,
                ..AIR
            },
        });
    }
    let mut tank = tank(&grid(), &[1.; 512], physics, &[&mesh], crossed).unwrap();
    let motion = RigidWallVelocity {
        translation_m_s: [side * H, 0., 0.],
        ..REST
    };
    // The water on one side also circles about x.
    let still = |x: f64, middle: f64| side * (x - middle) > 0.;
    let middle = (start + 0.5 * width) * H;
    let wave = |x: f64| (std::f64::consts::PI * x).sin();
    let psi = |y: f64, z: f64| 0.1 * wave(y) * wave(z);
    tank.initialize_velocity(motion, |axis, p| {
        let [x, y, z] = p.map(|i| i as f64 * H);
        let half = 0.5 * H;
        match axis {
            Axis::X => side * H,
            _ if still(x + half, middle) => 0.,
            Axis::Y => (psi(y, z + H) - psi(y, z)) / H,
            Axis::Z => (psi(y, z) - psi(y + H, z)) / H,
        }
    })
    .unwrap();
    let mut worst = 0f64;
    let mut circling = 0f64;
    for step in 1..=20 {
        tank.step(0.05, motion, |_| false).unwrap();
        let middle = middle + side * H * 0.05 * f64::from(step);
        for axis in [Axis::Y, Axis::Z] {
            let grid = tank.state().geometry();
            let open = tank.state().cut_cell_geometry().unwrap().open_areas(axis);
            let [nx, ny, _] = grid.face_counts(axis);
            for (i, &u) in tank.state().velocity(axis).iter().enumerate() {
                let p = [i % nx, i / nx % ny, i / (nx * ny)];
                let x = grid.face_position(axis, p).unwrap()[0];
                if open[i] == 0. {
                    continue;
                }
                let side = if still(x, middle) {
                    &mut worst
                } else {
                    &mut circling
                };
                *side = side.max(u.abs());
            }
        }
    }
    assert!(circling > 0.2, "{circling}");
    worst
}

#[test]
fn water_does_not_pass_its_momentum_through_a_thin_plate() {
    for width in [1.1, 1.5, 1.9, 2.4] {
        for side in [1., -1.] {
            let speed = speed_behind_a_plate(width, side);
            println!("{width} voxels, side {side}: {speed:.2e} m/s");
            assert!(speed < 1e-9, "{width} voxels, side {side}: {speed} m/s");
        }
    }
}
