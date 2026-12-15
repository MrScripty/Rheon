//! A diamond with its tips on grid lines has both straight and turning
//! neighbours for cells with an otherwise identical triangular dry cut.
use rheon::{
    Axis, CollisionMesh, CutCellGeometry, GridGeometry, MeshPolicy, PressureSettings,
    voxel_material::{
        AdaptiveCutCells, CutWallStencil, Inflow, MaterialPair, MaterialProperties, OpenBoundaries,
        OpenFace, PressureBackend, RefinedCutCells, TemporalTolerance, VoxelMaterialConfig,
        VoxelMaterialError as Error, VoxelMaterialPhysics, VoxelMaterialSimulation as Simulation,
        VoxelMaterialStage as Stage, VoxelMaterialState,
    },
};

const H: f64 = 1. / 16.;
const R: f64 = 2.5 * H;
const MU: f64 = 0.01;
const DT: f64 = 1. / 2048.;
const LIMIT: usize = 32 << 20;

fn diamond(shift_cells: f64, radius_y: f64, spanning: bool) -> Simulation {
    let grid = GridGeometry::new([16, 16, 4], [H, H, 0.25], [0.; 3]).unwrap();
    let section = [[-R, 0.], [0., -radius_y], [R, 0.], [0., radius_y]]
        .map(|[x, y]| [0.5 + shift_cells * H + x, 0.5 + y]);
    prism(grid, section, spanning, 0.25)
}

fn prism(grid: GridGeometry, section: [[f64; 2]; 4], spanning: bool, speed_m_s: f64) -> Simulation {
    let caps = if spanning { [0., 1.] } else { [0.25, 0.75] };
    let vertices = caps
        .into_iter()
        .flat_map(|z| section.map(|[x, y]| [x, y, z]))
        .collect();
    let mut faces = vec![[0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7]];
    for i in 0..4 {
        let j = (i + 1) % 4;
        faces.extend([[i, j, j + 4], [i, j + 4, i + 4]]);
    }
    let mesh = CollisionMesh::new(vertices, faces, MeshPolicy::ConvexSolid).unwrap();
    let cut = if spanning {
        CutCellGeometry::from_periodic_prism(&grid, &mesh, Axis::Z, LIMIT)
    } else {
        CutCellGeometry::from_convex_mesh(&grid, &mesh, LIMIT)
    }
    .unwrap();
    let fluid = MaterialProperties::new(1., MU).unwrap();
    let inflow = Inflow {
        liquid_fraction: 1.,
        temperature_kelvin: 300.,
    };
    let mut open = OpenBoundaries::default();
    open.0[0] = [
        Some(OpenFace::VelocityInlet { speed_m_s, inflow }),
        Some(OpenFace::Pressure {
            pressure_pa: 0.,
            inflow,
        }),
    ];
    let mut sim = Simulation::new_with_cut_cells(
        grid.clone(),
        MaterialPair::new(fluid, fluid),
        &vec![1.; grid.cell_len()],
        VoxelMaterialConfig {
            gravity: [0.; 3],
            pressure: PressureSettings {
                relative_residual: 1e-11,
                absolute_residual: 1e-12,
                divergence_limit: 1e-8,
                max_iterations: 1000,
            },
            memory_limit: LIMIT,
        },
        VoxelMaterialPhysics {
            periodic_axes: [false, false, true],
            open_boundaries: open,
            ..Default::default()
        },
        PressureBackend::Multigrid,
        &cut,
    )
    .unwrap();
    sim.enable_integrated_inlet_ramp(2. * DT).unwrap();
    sim
}

fn near(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-11, "{a:e} vs {b:e}");
}

fn check_aligned(state: &VoxelMaterialState) {
    let cut = state.cut_cell_geometry().unwrap();
    let grid = cut.geometry();
    let [nx, ny, nz] = grid.counts();
    let mut counts = [0; 3];
    let mut peak: f64 = 0.;
    for row in state.cut_wall_units() {
        let u = row.unwrap();
        let k = u.wall.cell;
        let wet = cut.fluid_volumes()[k] / grid.cell_volume();
        let [x, y, _] = u.wall.centroid_m;
        // Each quadrant has two wet triangles, two dry triangles at a tip
        // and one dry triangle halfway along the straight edge.
        if wet < 0.5 {
            near(wet, 0.125);
            assert!(matches!(u.stencil, CutWallStencil::PrismAperture { .. }));
            counts[0] += 1;
            continue;
        }
        near(wet, 0.875);
        let tip = (x - 0.5).abs().min((y - 0.5).abs()) < H;
        if !tip || !state.uses_prism_corner_traction() {
            assert_eq!(u.stencil, CutWallStencil::FullCell);
            counts[1] += 1;
            continue;
        }
        counts[2] += 1;
        let CutWallStencil::PrismAperture {
            transverse_distance_m,
        } = u.stencil
        else {
            panic!("missing corner stencil at {x}, {y}")
        };
        // The wet half of each inward face starts at the wall. Its centre
        // is h/4 along the face, with a 45 degree normal projection.
        let distance = H / (4. * 2_f64.sqrt());
        near(transverse_distance_m, distance);
        near(u.normal_distance_m, distance.max(u.sample_distance_m));
        let s = u.wall.area_vector_m2;
        let speed = |d: usize, axis: Axis| {
            let mut face = [k % nx, k / nx % ny, k / (nx * ny)];
            face[d] += usize::from(s[d] < 0.);
            let id = grid.face_index(axis, face).unwrap();
            near(cut.open_areas(axis)[id], H * 0.25 / 2.);
            state.velocity(axis)[id]
        };
        let tangent = |a, b| (s[0] * b - s[1] * a) / s[0].hypot(s[1]);
        let shear = tangent(u.shear_pa[0], u.shear_pa[1]);
        let expected = MU * tangent(speed(0, Axis::X), speed(1, Axis::Y)) / distance;
        near(shear, expected);
        peak = peak.max(shear.abs());
    }
    let corner = if state.uses_prism_corner_traction() {
        8
    } else {
        0
    };
    assert_eq!(counts, [8 * nz, (12 - corner) * nz, corner * nz]);
    if corner > 0 && state.generation() > 0 {
        assert!(peak > 0.);
    }
}

#[test]
fn corner_rule_selects_only_turns_and_preserves_the_accepted_impulse() {
    let mut sim = diamond(0., R, true);
    sim.enable_prism_corner_traction().unwrap();
    sim.enable_prism_aperture_traction().unwrap();
    assert!(!sim.state().uses_prism_corner_traction());
    check_aligned(sim.state());
    sim.enable_prism_corner_traction().unwrap();
    assert_eq!(sim.enable_wall_strips(4), Err(Error::UnsupportedWallStrips));
    assert!(matches!(
        sim.step_with_open_wall_loads(DT, |s| s == Stage::BeforeCommit),
        Err(Error::Cancelled)
    ));
    assert_eq!(sim.state().time(), 0.);
    assert_eq!(sim.state().generation(), 0);
    for generation in 1..=3 {
        let (report, audit, loads) = sim.step_with_open_wall_loads(DT, |_| false).unwrap();
        let state = sim.state();
        assert!(state.uses_prism_corner_traction() && state.uses_prism_aperture_traction());
        assert_eq!(report.generation, generation);
        assert_eq!(report.dt, DT);
        near(state.time(), generation as f64 * DT);
        near(report.phase_masses[0], 1. - 2. * R * R);
        assert!(audit.closure_ns.iter().all(|x| x.abs() < 1e-12));
        let v = report.viscosity;
        assert!(v.spectral_bound * DT <= 1.);
        assert!(v.work_error <= v.work_budget);
        let walls = state.cut_cell_geometry().unwrap().walls();
        assert_eq!(loads.len(), walls.len());
        let drag: f64 = walls
            .iter()
            .zip(loads)
            .map(|(wall, load)| {
                let [x, y, _] = wall.area_vector_m2;
                x.hypot(y) * load.shear_pa[0]
            })
            .sum();
        near(drag * DT, audit.solid_viscosity_ns[0]);
        if generation > 1 {
            assert!(drag > 0. && v.dissipation > 0.);
        }
        check_aligned(state);
    }
}

#[test]
fn two_distinct_slopes_in_one_cell_retain_full_cell_sampling() {
    for shift in [-0.25, 0.25] {
        let mut sim = diamond(shift, R, true);
        sim.enable_prism_corner_traction().unwrap();
        assert!(sim.state().uses_prism_aperture_traction());
        let tip_column = if shift < 0. { 7 } else { 8 };
        let mut mixed = 0;
        for row in sim.state().cut_wall_units() {
            let u = row.unwrap();
            let i = u.wall.cell % 16;
            let j = u.wall.cell / 16 % 16;
            if i == tip_column && matches!(j, 5 | 10) {
                mixed += 1;
                assert_eq!(u.stencil, CutWallStencil::FullCell);
            }
        }
        assert_eq!(mixed, 2 * 2 * 4);
    }
}

#[test]
fn unequal_aperture_distances_at_a_turn_retain_full_cell_sampling() {
    // At the upper and lower tips the dry legs are h/4 and 5h/18.
    // The two partial faces then have different normal offsets.
    let mut sim = diamond(0., 2.25 * H, true);
    sim.enable_prism_corner_traction().unwrap();
    let mut tips = 0;
    for row in sim.state().cut_wall_units() {
        let u = row.unwrap();
        if matches!(u.wall.cell / 16 % 16, 5 | 10) {
            tips += 1;
            assert_eq!(u.stencil, CutWallStencil::FullCell);
        }
    }
    assert_eq!(tips, 2 * 2 * 4);
}

#[test]
fn translated_square_rejects_a_large_relative_error_in_a_tiny_opening() {
    let h = 0.1;
    let origin = 10_000.;
    let grid = GridGeometry::new([16, 16, 4], [h, h, 0.25], [origin, origin, 0.]).unwrap();
    let low = origin + 5. * h;
    let high = (origin + 11. * h).next_down();
    let section = [[low, low], [high, low], [high, high], [low, high]];
    // A slow ramp permits the initial pressure solve and an accepted
    // viscous step even with an opening only one world-space ULP wide.
    let mut sim = prism(grid, section, true, 1e-7);
    sim.enable_prism_wedge_traction().unwrap();
    let state = sim.state();
    let cut = state.cut_cell_geometry().unwrap();
    let grid = cut.geometry();
    let cell = [10, 10, 1];
    let k = grid.cell_index(cell).unwrap();
    let center = grid.cell_position(cell).unwrap();
    let mut count = 0;
    for row in state.cut_wall_units() {
        let u = row.unwrap();
        if u.wall.cell != k {
            continue;
        }
        count += 1;
        let (d, face) = if u.wall.area_vector_m2[0] > 0. {
            (0, Axis::Y)
        } else {
            (1, Axis::X)
        };
        let wet = cut.open_areas(face)[grid.face_index(face, cell).unwrap()] / (h * 0.25);
        let width = (center[d] - u.wall.centroid_m[d] + 0.5 * h) / h;
        // Subtraction in world coordinates loses half the opening, even
        // though the two fractions agree to within 1e-10 in absolute terms.
        assert!(wet > 0. && (width - wet).abs() < 1e-10);
        assert!((width / wet - 0.5).abs() < 1e-4);
        assert_eq!(u.stencil, CutWallStencil::FullCell);
    }
    assert_eq!(count, 2);
    let (_, _, work) = sim.step_with_open_wall_work(1e-5, |_| false).unwrap();
    let walls = sim.state().cut_cell_geometry().unwrap().walls();
    assert!(
        walls
            .iter()
            .zip(work.shear_dissipation_w)
            .any(|(wall, power)| wall.cell == k && power > 0.)
    );
}

#[test]
fn unsupported_or_late_selection_leaves_both_rules_off() {
    let mut late = diamond(0., R, true);
    late.step(DT, |_| false).unwrap();
    for mut sim in [late, diamond(0., R, false)] {
        assert_eq!(
            sim.enable_prism_corner_traction(),
            Err(Error::UnsupportedPrismTraction)
        );
        assert!(!sim.state().uses_prism_corner_traction());
        assert!(!sim.state().uses_prism_aperture_traction());
    }
}

#[test]
fn adaptive_and_nested_states_keep_the_last_selection() {
    let make = || {
        let mut sim = diamond(0., R, true);
        sim.enable_prism_corner_traction().unwrap();
        sim.enable_prism_aperture_traction().unwrap();
        assert!(!sim.state().uses_prism_corner_traction());
        sim.enable_prism_corner_traction().unwrap();
        sim
    };
    let mut direct = make();
    let mut adaptive = AdaptiveCutCells::new(
        make(),
        TemporalTolerance {
            phase_m3: 1.,
            speed_m_s: 1.,
            force_n: 1.,
            torque_n_m: 1.,
        },
    )
    .unwrap();
    for _ in 0..3 {
        let report = adaptive.step(DT, |_| false).unwrap();
        for half in report.halves {
            let control = direct.step(half.dt, |_| false).unwrap();
            assert_eq!(half.solid_load, control.solid_load);
        }
        assert!(adaptive.state().uses_prism_corner_traction());
        for axis in [Axis::X, Axis::Y, Axis::Z] {
            assert_eq!(
                adaptive.state().velocity(axis),
                direct.state().velocity(axis)
            );
        }
    }
    let nested = RefinedCutCells::new(make(), 2, LIMIT).unwrap();
    assert!(nested.coarse().uses_prism_corner_traction());
    assert!(nested.fine().uses_prism_corner_traction());
}
