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

fn panel(cut: &CutCellGeometry) -> CutCellWall {
    let cell = cut.geometry().cell_index([4, 5, 5]).unwrap();
    *cut.walls()
        .iter()
        .find(|p| p.cell == cell && p.area_vector_m2[1] < 0. && p.area_vector_m2[2] < 0.)
        .unwrap()
}

#[test]
fn one_sided_samples_recover_linear_shear_and_ignore_the_exterior() {
    for (sides, slope) in [(8, 0.), (16, 0.125)] {
        let mut state = pipe(sides, 0.875, slope);
        let cut = state.cut_cell_geometry().unwrap().clone();
        let patch = panel(&cut);
        let area = patch_area(&patch).unwrap();
        let n = patch.area_vector_m2.map(|c| c / area);
        let g = [0.375, 0.375 * slope - n[2], n[1]];
        let center = cut.solid_centroid_m();
        let wall = RigidWallVelocity {
            translation_m_s: [0.125, -0.25, 0.375],
            angular_velocity_rad_s: [0.5, 0., 0.],
            pivot_m: center,
        };
        // Add a normal velocity to test its elimination. All face
        // centres beyond the bore carry an unrelated large velocity.
        let field = |p: [f64; 3]| {
            let [x, y, z] = p.map(|a| a / H);
            if !(2.0..8.0).contains(&x) || (y - 5.0625 - slope * (x - 5.)).hypot(z - 5.) > 1. {
                return [10.; 3];
            }
            let offset = (0..3)
                .map(|d| n[d] * (p[d] - patch.centroid_m[d]))
                .sum::<f64>();
            let speed = [
                0.125,
                -0.25 - 0.5 * (p[2] - center[2]),
                0.375 + 0.5 * (p[1] - center[1]),
            ];
            std::array::from_fn(|d| speed[d] + offset * g[d] + 0.625 * n[d])
        };
        set_field(&mut state, field);
        let grid = state.geometry();
        let mut work = Workspace::new(grid, LIMIT).unwrap();
        let mu = 0.75 * MU;
        let (force, distance) = work
            .oblique_shear(&state, &cut, Mover::only(wall), &patch, area, mu)
            .unwrap();
        assert!(distance >= 0.5 * H);
        for d in 0..3 {
            near(force[d], mu * area * g[d]);
            near(work.wall_reaction.force_n[d], force[d]);
        }
        let mut power = 0.;
        for axis in Axis::ALL {
            let d = axis.index();
            let [nx, ny, _] = grid.face_counts(axis);
            for (i, &load) in work.ku[d].iter().enumerate().filter(|(_, f)| **f != 0.) {
                let p = grid
                    .face_position(axis, [i % nx, i / nx % ny, i / (nx * ny)])
                    .unwrap();
                assert_ne!(field(p), [10.; 3]);
                assert!(cut.open_areas(axis)[i] > 0.);
                power += load * field(p)[d];
            }
        }
        let reaction = work.wall_reaction;
        let prescribed = -(0..3)
            .map(|d| {
                reaction.force_n[d] * wall.translation_m_s[d]
                    + reaction.torque_n_m[d] * wall.angular_velocity_rad_s[d]
            })
            .sum::<f64>();
        assert!(work.dissipation > 0.);
        near(work.prescribed_power, prescribed);
        near(work.dissipation, power + prescribed);
    }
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
    set_field(&mut state, |[_, y, z]| [0.125, 0.25 - z, y - 0.75]);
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
    assert_eq!(state.velocity, before);
    assert_eq!(report.dissipation, 0.);
    assert_eq!(report.wall_reaction, ForceTorque::default());
    assert_eq!(report.prescribed_work_j, 0.);
}

#[test]
fn an_unresolved_bore_cannot_take_mac_samples_across_its_wall() {
    let state = pipe(8, 0.375, 0.);
    let cut = state.cut_cell_geometry().unwrap();
    let patch = panel(cut);
    let area = patch_area(&patch).unwrap();
    let mut work = Workspace::new(state.geometry(), LIMIT).unwrap();
    assert_eq!(
        work.oblique_shear(&state, cut, Mover::only(REST), &patch, area, MU),
        Err(Error::UnresolvedWallSample { cell: patch.cell })
    );
    assert_eq!(work.wall_reaction, ForceTorque::default());
    assert_eq!(work.dissipation, 0.);
}
