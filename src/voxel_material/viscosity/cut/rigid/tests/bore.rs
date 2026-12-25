use super::*;

// Extrude a polygonal annulus between two X stations. A sloping
// centreline exercises panels with all three normal components.
fn pipe(sides: usize, inner: f64, slope: f64) -> State {
    let mut points = Vec::new();
    let angle = std::f64::consts::PI / sides as f64;
    for half_width in [1.875, inner] {
        let radius = half_width / angle.cos();
        for x in [2., 8.] {
            for i in 0..sides {
                let (s, c) = ((2 * i + 1) as f64 * angle).sin_cos();
                points.push([
                    x * H,
                    (5.0625 + slope * (x - 5.) + c * radius) * H,
                    (5. + s * radius) * H,
                ]);
            }
        }
    }
    let mut triangles = Vec::new();
    let mut quad = |a, b, c, d| triangles.extend([[a, b, c], [a, c, d]]);
    let n = sides;
    for i in 0..n {
        let j = (i + 1) % n;
        quad(i, j, j + n, i + n);
        quad(i + 2 * n, i + 3 * n, j + 3 * n, j + 2 * n);
        quad(i, i + 2 * n, j + 2 * n, j);
        quad(i + n, j + n, j + 3 * n, i + 3 * n);
    }
    let mesh = CollisionMesh::new(points, triangles, MeshPolicy::TwoSidedSurface).unwrap();
    let grid = GridGeometry::new([10; 3], [H; 3], [0.; 3]).unwrap();
    let cut =
        CutCellGeometry::from_fragmented_shell(&grid, &mesh, Default::default(), LIMIT).unwrap();
    let material = MaterialProperties::new(RHO, MU).unwrap();
    State::new_with_solid(
        grid,
        MaterialPair::new(material, material),
        &[1.; 1000],
        [false; 3],
        Some(OccupiedSolid::Cut(cut)),
        LIMIT,
    )
    .unwrap()
}

#[test]
fn the_whole_bore_can_translate_and_spin_without_work_or_drag() {
    let mut state = pipe(8, 1.125, 0.);
    assert!(state.cut_cell_geometry().unwrap().has_split_cells());
    state.open.0 = [[Some(OpenFace::Pressure {
        pressure_pa: 0.,
        inflow: Inflow {
            liquid_fraction: 1.,
            temperature_kelvin: 293.15,
        },
    }); 2]; 3];
    let wall = RigidWallVelocity {
        pivot_m: [0.5; 3],
        angular_velocity_rad_s: [1., 0., 0.],
        translation_m_s: [0.125, -0.25, -0.25],
    };
    set_openings(&mut state, |[_, y, z]| [0.125, 0.25 - z, y - 0.75]);
    let before = state.velocity.clone();
    let mut work = Workspace::new(state.geometry(), LIMIT).unwrap();
    let bytes = work.allocated_bytes();
    let data = Fragments::initial(
        &state,
        &mut crate::voxel_material::moving::fragments::Budget {
            used: 0,
            limit: LIMIT,
        },
    )
    .unwrap();
    let report = work
        .apply_rigid_wall(&mut state, Walls(&[wall]), Some(&data), 1e-7, || false)
        .unwrap();
    assert_eq!(work.allocated_bytes(), bytes);
    unchanged(&state, &before);
    near(report.dissipation, 0.);
    for d in 0..3 {
        near(report.wall_reaction.force_n[d], 0.);
        near(report.wall_reaction.torque_n_m[d], 0.);
    }
    near(report.prescribed_work_j, 0.);
}
