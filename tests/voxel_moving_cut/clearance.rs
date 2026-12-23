//! Independent solid motion through diagonal channels and inside open brackets.
use super::*;
use rheon::CutCellError;

const N: usize = 14;
const NZ: usize = 6;
const DT: f64 = 1. / 32.;

fn domain() -> GridGeometry {
    GridGeometry::new([N as u64, N as u64, NZ as u64], [H; 3], [0.; 3]).unwrap()
}

// Each long side is y - x = offset ± 1.25 in lattice coordinates.
fn rail(offset: f64) -> CollisionMesh {
    let start = if offset < 0. { 5. } else { 2. };
    let base = box_mesh([start, -1.25, 1.5], [start + 7., 1.25, 4.5]);
    let vertices = base
        .vertices()
        .iter()
        .map(|&[x, v, z]| [x, x + v + offset * H, z])
        .collect();
    CollisionMesh::new(vertices, base.triangles().to_vec(), MeshPolicy::ConvexSolid).unwrap()
}

// U-shaped section with a 7.5-cell-wide notch and two-cell-thick arms.
fn bracket() -> CollisionMesh {
    let ring = [
        [1.25, 1.25],
        [12.75, 1.25],
        [12.75, 11.75],
        [10.75, 11.75],
        [10.75, 3.25],
        [3.25, 3.25],
        [3.25, 11.75],
        [1.25, 11.75],
    ];
    let vertices = [1.5, 4.5]
        .into_iter()
        .flat_map(|z| ring.map(|[x, y]| [x * H, y * H, z * H]))
        .collect();
    let mut triangles = Vec::new();
    for i in 0..8 {
        let j = (i + 1) % 8;
        triangles.extend([[i, j, j + 8], [i, j + 8, i + 8]]);
    }
    for [i, j, k] in [
        [0, 1, 4],
        [0, 4, 5],
        [1, 2, 3],
        [1, 3, 4],
        [0, 5, 6],
        [0, 6, 7],
    ] {
        triangles.extend([[i, k, j], [i + 8, j + 8, k + 8]]);
    }
    CollisionMesh::new(vertices, triangles, MeshPolicy::TwoSidedSurface).unwrap()
}

// Independently rasterize each source. Infer wall ownership from the
// isolated cuts, then integrate the imposed rigid flux in each wet cell.
fn check(tank: &MovingCutTank, walls: &[RigidWallVelocity; 2]) {
    let state = tank.state();
    let cut = state.cut_cell_geometry().unwrap();
    let grid = state.geometry();
    let [a, b] = [0, 1].map(|i| {
        CutCellGeometry::from_closed_mesh(grid, cut.body_source(i).unwrap(), LIMIT).unwrap()
    });
    let mut owners = vec![None; grid.cell_len()];
    let mut flux = vec![0.; grid.cell_len()];
    for (id, source) in [&a, &b].into_iter().enumerate() {
        assert!(!source.walls().is_empty());
        let w = walls[id];
        let [vx, vy, vz] = w.translation_m_s;
        let omega = w.angular_velocity_rad_s[2];
        for patch in source.walls() {
            owners[patch.cell] = Some(id);
            let [x, y, _] = patch.centroid_m;
            let ux = vx - omega * (y - w.pivot_m[1]);
            let uy = vy + omega * (x - w.pivot_m[0]);
            let [ax, ay, az] = patch.area_vector_m2;
            flux[patch.cell] -= ux * ax + uy * ay + vz * az;
        }
    }
    assert_eq!(cut.walls().len(), a.walls().len() + b.walls().len());
    for (i, patch) in cut.walls().iter().enumerate() {
        assert_eq!(cut.wall_body(i), owners[patch.cell]);
    }
    for axis in AXES {
        for (i, &area) in cut.open_areas(axis).iter().enumerate() {
            let expected = a.open_areas(axis)[i] + b.open_areas(axis)[i] - H * H;
            assert!((area - expected).abs() < 1e-13);
        }
    }
    for (i, mut q) in flux.into_iter().enumerate() {
        let expected = a.fluid_volumes()[i] + b.fluid_volumes()[i] - H.powi(3);
        assert!((cut.fluid_volumes()[i] - expected).abs() < 1e-13);
        if expected > 1e-13 {
            assert!((state.liquid_fraction()[i] - 0.375).abs() < 1e-10);
        }
        let p = [i % N, i / N % N, i / (N * N)];
        for (d, axis) in AXES.into_iter().enumerate() {
            let face = |p| {
                let j = grid.face_index(axis, p).unwrap();
                cut.open_areas(axis)[j] * state.velocity(axis)[j]
            };
            let mut hi = p;
            hi[d] += 1;
            q += face(hi) - face(p);
        }
        assert!(q.abs() < 3e-10, "residual {q:e} in {p:?}");
    }
}

fn run(meshes: [&CollisionMesh; 2], mut walls: [RigidWallVelocity; 2]) {
    let [(lo, hi), (other_lo, other_hi)] = meshes.map(CollisionMesh::bounds);
    assert!((0..3).all(|d| lo[d] < other_hi[d] && other_lo[d] < hi[d]));
    let grid = domain();
    let cut = CutCellGeometry::from_closed_bodies(&grid, &meshes, LIMIT).unwrap();
    for (id, source) in meshes.into_iter().enumerate() {
        assert_eq!(cut.body_source(id), Some(source));
    }
    let inflow = Inflow {
        liquid_fraction: 0.375,
        temperature_kelvin: 293.15,
    };
    let speed = 0.08;
    let mut physics = Physics::default();
    physics.open_boundaries.0[0] = [
        Some(OpenFace::VelocityInlet {
            speed_m_s: speed,
            inflow,
        }),
        Some(OpenFace::Pressure {
            pressure_pa: 0.,
            inflow,
        }),
    ];
    let initial = vec![inflow.liquid_fraction; grid.cell_len()];
    let sim = Simulation::new_with_cut_cells(
        grid,
        MaterialPair::water_air(),
        &initial,
        config(),
        physics,
        PressureBackend::Cpu,
        &cut,
    )
    .unwrap();
    let mut tank = MovingCutTank::new(sim).unwrap();
    tank.initialize_body_velocities(&walls, |_, _| 0.).unwrap();
    check(&tank, &walls);
    let report = tank.step_bodies(DT, &walls, |_| false).unwrap();
    let exchanged = speed * DT * (N * NZ) as f64 * H * H;
    let [entry, exit] = &report.transport.open_exchange[0];
    assert!((entry.volume_in_m3.iter().sum::<f64>() - exchanged).abs() < 1e-12);
    let net = exit.volume_out_m3.iter().sum::<f64>() - exit.volume_in_m3.iter().sum::<f64>();
    assert!((net - exchanged).abs() < 1e-11);
    assert!(
        report
            .cumulative_phase_errors_m3
            .iter()
            .all(|e| e.abs() < 1e-11)
    );
    let end = tank.state().cut_cell_geometry().unwrap();
    for (id, wall) in walls.iter_mut().enumerate() {
        for d in 0..3 {
            let shift = DT * wall.translation_m_s[d];
            wall.pivot_m[d] += shift;
            let expected = cut.body_centroid_m(id).unwrap()[d] + shift;
            assert!((end.body_centroid_m(id).unwrap()[d] - expected).abs() < 1e-13);
        }
    }
    check(&tank, &walls);
}

#[test]
fn parallel_oblique_rails_move_independently_through_open_flow() {
    // The projected gap is 2.75 along (-1,1,0). A cell spans only 2.
    let walls = [-0.0625, 0.0625].map(|v| RigidWallVelocity {
        translation_m_s: [0., v, 0.],
        ..REST
    });
    run([&rail(-2.625), &rail(2.625)], walls);
}

#[test]
fn motor_moves_inside_a_stationary_concave_bracket() {
    let motor = box_mesh([5.75, 5.75, 1.75], [8.25, 8.25, 4.25]);
    let motion = RigidWallVelocity {
        translation_m_s: [0.0625, 0., 0.],
        angular_velocity_rad_s: [0., 0., 0.4],
        pivot_m: [7. * H, 7. * H, 3. * H],
    };
    run([&bracket(), &motor], [REST, motion]);
}

#[test]
fn overlapping_touching_and_one_cell_gaps_remain_excluded() {
    let grid = domain();
    for offset in [1., 1.25, 2., 2.25] {
        assert!(matches!(
            CutCellGeometry::from_closed_bodies(&grid, &[&rail(-offset), &rail(offset)], LIMIT),
            Err(CutCellError::BodyClearance)
        ));
    }
    let fixed = bracket();
    for x in [3., 3.25, 4., 4.25] {
        let motor = box_mesh([x, 5.75, 1.75], [x + 2.5, 8.25, 4.25]);
        assert!(matches!(
            CutCellGeometry::from_closed_bodies(&grid, &[&fixed, &motor], LIMIT),
            Err(CutCellError::BodyClearance)
        ));
    }
}

#[test]
fn approaching_rails_reject_a_step_that_would_close_the_clearance() {
    // The gap along (-1,1,0) would shrink from 2.125 to 1.875.
    let mut tank = MovingCutTank::new_with_fragmented_bodies(
        domain(),
        MaterialPair::water_air(),
        &[0.375; N * N * NZ],
        config(),
        Physics::default(),
        PressureBackend::Cpu,
        &[&rail(-2.3125), &rail(2.3125)],
    )
    .unwrap();
    let before = tank.state().cut_cell_geometry().unwrap().clone();
    let walls = [0.5, -0.5].map(|v| RigidWallVelocity {
        translation_m_s: [0., v, 0.],
        ..REST
    });
    assert!(matches!(
        tank.step_bodies(DT, &walls, |_| false),
        Err(Error::MovingGeometry(CutCellError::BodyClearance))
    ));
    assert_eq!(tank.state().generation(), 0);
    assert_eq!(tank.state().cut_cell_geometry(), Some(&before));
}
