//! Analytic surface distances and independently reconstructed wall units.
use rheon::{
    Axis, CollisionMesh, CutCellGeometry, GridGeometry, MeshPolicy, PressureSettings,
    voxel_material::{
        MaterialPair, MaterialProperties, NoSlipWalls, PressureBackend, RefinedCutCells,
        VoxelMaterialConfig, VoxelMaterialError as Error, VoxelMaterialPhysics,
        VoxelMaterialSimulation as Simulation,
    },
};

#[path = "voxel_wall_units_contract/planar.rs"]
mod planar;

const LIMIT: usize = 64 << 20;
type Point = [f64; 3];

fn prism(low: Point, high: Point) -> CollisionMesh {
    let vertices = (0..8)
        .map(|i| std::array::from_fn(|d| if i & (1 << d) == 0 { low[d] } else { high[d] }))
        .collect();
    CollisionMesh::new(
        vertices,
        vec![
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
        ],
        MeshPolicy::ConvexSolid,
    )
    .unwrap()
}

fn flow(
    grid: &GridGeometry,
    mesh: &CollisionMesh,
    physics: VoxelMaterialPhysics<'_>,
    fraction: f64,
    viscosity: f64,
) -> Simulation {
    let cut = CutCellGeometry::from_closed_mesh(grid, mesh, LIMIT).unwrap();
    let materials = MaterialPair::new(
        MaterialProperties::new(4., viscosity).unwrap(),
        MaterialProperties::new(1., 0.03).unwrap(),
    );
    Simulation::new_with_cut_cells(
        grid.clone(),
        materials,
        &vec![fraction; grid.cell_len()],
        VoxelMaterialConfig {
            gravity: [1., 0., 0.],
            pressure: PressureSettings {
                relative_residual: 1e-10,
                absolute_residual: 1e-12,
                divergence_limit: 1e-8,
                max_iterations: 2000,
            },
            memory_limit: LIMIT,
        },
        physics,
        PressureBackend::Multigrid,
        &cut,
    )
    .unwrap()
}

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-12, "{a} vs {b}");
}

// Project onto the six rectangular faces, also valid for internal points.
fn box_distance(point: Point, lo: Point, hi: Point) -> f64 {
    let mut nearest = f64::INFINITY;
    for normal in 0..3 {
        for face in [lo[normal], hi[normal]] {
            let mut squared = 0.;
            for d in 0..3 {
                let q = if d == normal {
                    face
                } else {
                    point[d].clamp(lo[d], hi[d])
                };
                squared += (point[d] - q).powi(2);
            }
            nearest = nearest.min(squared.sqrt());
        }
    }
    nearest
}

#[test]
fn periodic_edges_corners_and_exterior_walls_on_a_shifted_anisotropic_grid() {
    let g = GridGeometry::new([12, 10, 10], [0.25, 0.5, 0.125], [-2., 1., -1.]).unwrap();
    let lo = [-1.625, 2.125, -0.84];
    let hi = [-0.8, 4.3, -0.44];
    let sim = flow(
        &g,
        &prism(lo, hi),
        VoxelMaterialPhysics {
            periodic_axes: [true, false, true],
            no_slip_walls: NoSlipWalls([[false; 2], [true, false], [false; 2]]),
            ..Default::default()
        },
        1.,
        0.02,
    );
    let state = sim.state();
    let field = state.wall_distances(LIMIT, || false).unwrap();
    assert_eq!(field.geometry(), &g);
    assert_eq!(field.distance_m([12, 0, 0]), None);
    let mut dry = 0;
    let mut on_surface = 0;
    for i in 0..g.cell_len() {
        let cell = [i % 12, i / 12 % 10, i / 120];
        if state.density(i).is_none() {
            assert_eq!(field.distance_m(cell), None);
            dry += 1;
            continue;
        }
        let [x, y, z] = g.cell_position(cell).unwrap();
        let mut expected = y - 1.;
        // Independently enumerate all nine near copies on the periodic torus.
        for dx in [-3., 0., 3.] {
            for dz in [-1.25, 0., 1.25] {
                expected = expected.min(box_distance([x + dx, y, z + dz], lo, hi));
            }
        }
        close(field.distance_m(cell).unwrap(), expected);
        on_surface += usize::from(expected == 0.);
    }
    assert!(dry > 0 && on_surface > 0);
}

#[test]
fn oblique_face_both_windings_and_payload_gates() {
    let grid = GridGeometry::new([12; 3], [0.125; 3], [0.; 3]).unwrap();
    let bytes = grid.cell_len() * size_of::<f64>();
    for reverse in [false, true] {
        let mut triangles = vec![[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]];
        if reverse {
            for ids in &mut triangles {
                ids.swap(0, 1);
            }
        }
        let mesh = CollisionMesh::new(
            vec![
                [0.375; 3],
                [1., 0.375, 0.375],
                [0.375, 1., 0.375],
                [0.375, 0.375, 1.],
            ],
            triangles,
            MeshPolicy::ConvexSolid,
        )
        .unwrap();
        let sim = flow(&grid, &mesh, Default::default(), 1., 0.02);
        let state = sim.state();
        assert_eq!(
            state.wall_distances(bytes - 1, || false).unwrap_err(),
            Error::BufferLimit {
                required: bytes,
                limit: bytes - 1
            }
        );
        let mut polls = 0;
        assert_eq!(
            state
                .wall_distances(bytes, || {
                    polls += 1;
                    polls == 3
                })
                .unwrap_err(),
            Error::Cancelled
        );
        let field = state.wall_distances(bytes, || false).unwrap();
        assert_eq!(field.allocated_bytes(), bytes);
        for i in 5..10 {
            let x = (i as f64 + 0.5) * 0.125;
            close(
                field.distance_m([i; 3]).unwrap(),
                (3. * x - 1.75) / 3_f64.sqrt(),
            );
        }
        assert_eq!(state.generation(), 0);
    }
}

#[test]
fn fine_grid_uses_the_physical_domain_and_ignores_artificial_planes() {
    let grid = GridGeometry::new([12; 3], [1.; 3], [0.; 3]).unwrap();
    let lo = [3.25; 3];
    let hi = [7.75; 3];
    let sim = flow(
        &grid,
        &prism(lo, hi),
        VoxelMaterialPhysics {
            no_slip_walls: NoSlipWalls([[true, false], [false; 2], [false; 2]]),
            ..Default::default()
        },
        1.,
        0.02,
    );
    let run = RefinedCutCells::new(sim, 2, 0).unwrap();
    assert_eq!(
        run.fine().wall_distances(LIMIT, || false).unwrap_err(),
        Error::UnsupportedWallRefinement
    );
    let field = run.fine_wall_distances(LIMIT, || false).unwrap();
    let g = run.fine().geometry();
    assert_eq!(field.geometry(), g);
    assert_eq!(g.origin(), [1.; 3]);
    let [nx, ny, _] = g.counts();
    for i in 0..g.cell_len() {
        if run.fine().density(i).is_none() {
            continue;
        }
        let cell = [i % nx, i / nx % ny, i / (nx * ny)];
        let p = g.cell_position(cell).unwrap();
        close(
            field.distance_m(cell).unwrap(),
            box_distance(p, lo, hi).min(p[0]),
        );
    }
}

#[test]
fn wall_units_use_the_viscous_sample_and_wall_cell_properties() {
    let grid = GridGeometry::new([10; 3], [0.1; 3], [0.; 3]).unwrap();
    let mesh = prism([0.33; 3], [0.71; 3]);
    for (fraction, viscosity) in [(0., 0.01), (1., 0.01), (0.25, 0.01), (1., 0.)] {
        let mut sim = flow(
            &grid,
            &mesh,
            VoxelMaterialPhysics {
                periodic_axes: [true; 3],
                ..Default::default()
            },
            fraction,
            viscosity,
        );
        for item in sim.state().cut_wall_units() {
            let u = item.unwrap();
            assert_eq!(u.friction_velocity_m_s, 0.);
            assert_eq!(u.y_plus, (viscosity != 0.).then_some(0.));
        }
        sim.step(0.002, |_| false).unwrap();
        let state = sim.state();
        let rho = 1. + 3. * fraction;
        let mu = viscosity * fraction + 0.03 * (1. - fraction);
        let mut moving = 0;
        let cut = state.cut_cell_geometry().unwrap();
        let mut count = 0;
        for (units, shear) in state.cut_wall_units().zip(state.cut_wall_shear_pa()) {
            let u = units.unwrap();
            let (wall, shear) = shear.unwrap();
            assert_eq!(u.wall, wall);
            assert_eq!(u.shear_pa, shear);
            let n = wall
                .area_vector_m2
                .iter()
                .position(|x| x.abs() > 1e-16)
                .unwrap();
            let sample = u.sample_cell;
            assert_eq!(
                cut.fluid_volumes()[grid.cell_index(sample).unwrap()],
                grid.cell_volume()
            );
            let distance = (grid.cell_position(sample).unwrap()[n] - wall.centroid_m[n]).abs();
            close(u.normal_distance_m, distance);
            let mut speed_sq = 0.;
            for (d, axis) in [Axis::X, Axis::Y, Axis::Z].into_iter().enumerate() {
                if n == d {
                    continue;
                }
                let mut high = sample;
                high[d] += 1;
                let velocity = |q| state.velocity(axis)[grid.face_index(axis, q).unwrap()];
                let speed = 0.5 * (velocity(sample) + velocity(high));
                close(u.shear_pa[d], mu * speed / distance);
                speed_sq += speed * speed;
            }
            let speed = speed_sq.sqrt();
            moving += usize::from(speed > 1e-6);
            close(
                u.friction_velocity_m_s,
                (mu * speed / (distance * rho)).sqrt(),
            );
            if mu == 0. {
                assert_eq!(u.y_plus, None);
            } else {
                close(u.y_plus.unwrap(), (distance * rho * speed / mu).sqrt());
            }
            count += 1;
        }
        assert_eq!(count, cut.walls().len());
        assert!(moving > 0);
    }
}

#[test]
fn interval_spacing_uses_the_viscous_stage_and_resets_between_steps() {
    let grid = GridGeometry::new([10; 3], [0.1; 3], [0.; 3]).unwrap();
    let mesh = prism([0.31; 3], [0.69; 3]);
    for viscosity in [0., 0.01] {
        let mut sim = flow(
            &grid,
            &mesh,
            VoxelMaterialPhysics {
                periodic_axes: [true; 3],
                ..Default::default()
            },
            1.,
            viscosity,
        );
        for step in 1..=2 {
            let report = sim.step(0.002, |_| false).unwrap();
            let shear = report.viscosity.cut_wall_shear.unwrap();
            if viscosity == 0. {
                assert_eq!(shear.y_plus, None);
                continue;
            }
            let y = shear.y_plus.unwrap();
            close(y.defined_area_m2, 6. * 0.38_f64.powi(2));
            close(y.total_area_m2, y.defined_area_m2);
            // At a fixed normal spacing and constant material properties,
            // the maximum traction determines the maximum y+.
            close(y.peak_normal_distance_m, 0.06);
            let speed = (shear.peak_magnitude_pa / 4.).sqrt();
            close(y.peak_friction_velocity_m_s, speed);
            close(y.peak, 0.06 * speed * 4. / viscosity);
            if step == 1 {
                // Gravity follows viscosity, so the endpoint already has
                // shear while the first interval's viscous sample is at rest.
                assert_eq!((y.mean, y.peak), (0., 0.));
                assert!(
                    sim.state()
                        .cut_wall_units()
                        .any(|u| u.unwrap().y_plus.unwrap() > 0.)
                );
            } else {
                assert!(y.peak > y.mean && y.mean > 0.);
            }
        }
    }
}

#[test]
fn concave_bracket_distances_match_its_six_sided_extrusion() {
    use rheon::mesh_import::{MeshPlacement, import_mesh};
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/scenes/cut-bracket.obj");
    let part = import_mesh(&path, MeshPlacement::default()).unwrap();
    let mesh =
        CollisionMesh::new(part.vertices, part.triangles, MeshPolicy::TwoSidedSurface).unwrap();
    let g = GridGeometry::new([16; 3], [1. / 16.; 3], [0.; 3]).unwrap();
    let sim = flow(&g, &mesh, Default::default(), 1., 0.001);
    let state = sim.state();
    let distances = state.wall_distances(LIMIT, || false).unwrap();
    // The bracket footprint consists of two perpendicular arms. The six
    // side rectangles bound the perimeter. Over an arm, also consider
    // both horizontal end caps. No mesh triangles enter the oracle.
    for i in 0..g.cell_len() {
        if state.density(i).is_none() {
            continue;
        }
        let q = [i % 16, i / 16 % 16, i / 256];
        let [x, y, z] = g.cell_position(q).unwrap();
        let over_arm =
            (0.21..=0.79).contains(&x) && (0.21..=0.79).contains(&y) && (x <= 0.42 || y <= 0.42);
        let mut distance = if over_arm {
            (z - 0.28).abs().min((z - 0.72).abs())
        } else {
            f64::INFINITY
        };
        let dz = z - z.clamp(0.28, 0.72);
        for (a, b) in [(x, y), (y, x)] {
            for (fixed, low, high) in [(0.21, 0.21, 0.79), (0.42, 0.42, 0.79), (0.79, 0.21, 0.42)] {
                distance = distance.min((a - fixed).hypot(b - b.clamp(low, high)).hypot(dz));
            }
        }
        close(distances.distance_m(q).unwrap(), distance);
    }
}

#[test]
fn no_cut_geometry_means_no_patch_samples_or_distance_field() {
    let g = GridGeometry::new([4; 3], [0.1; 3], [0.; 3]).unwrap();
    let state = rheon::voxel_material::VoxelMaterialState::new(
        g,
        MaterialPair::water_air(),
        &[0.; 64],
        LIMIT,
    )
    .unwrap();
    assert_eq!(state.cut_wall_units().count(), 0);
    assert_eq!(
        state.wall_distances(LIMIT, || false).unwrap_err(),
        Error::IncompatibleSolidGeometry
    );
}
