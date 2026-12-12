//! Independent flux, geometry, conservation and lifecycle checks on two grids.
use rheon::{
    Axis, CollisionMesh, CutCellGeometry, GridGeometry, MeshPolicy, PressureSettings,
    voxel_material::{
        MaterialPair, MaterialProperties, MomentumTransport, PressureBackend, RefinedCutCells,
        VoxelMaterialConfig, VoxelMaterialError as Error, VoxelMaterialPhysics,
        VoxelMaterialSimulation as Simulation, VoxelMaterialStage as Stage,
        VoxelMaterialState as State, WallBlock,
    },
};

const LIMIT: usize = 64 << 20;
const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];

fn setup(n: u64, backend: PressureBackend, periodic: bool, phase: f64, limit: usize) -> Simulation {
    setup_method(
        n,
        backend,
        periodic,
        phase,
        limit,
        MomentumTransport::Centered,
    )
}

fn setup_method(
    n: u64,
    backend: PressureBackend,
    periodic: bool,
    phase: f64,
    limit: usize,
    momentum_transport: MomentumTransport,
) -> Simulation {
    let grid = GridGeometry::new([n; 3], [1. / n as f64; 3], [0.; 3]).unwrap();
    let mut vertices = Vec::new();
    for d in 0..3 {
        for sign in [-1., 1.] {
            let mut p = [0.5; 3];
            p[d] += sign * 0.145;
            vertices.push(p);
        }
    }
    let triangles = vec![
        [0, 4, 2],
        [0, 2, 5],
        [0, 3, 4],
        [0, 5, 3],
        [1, 2, 4],
        [1, 5, 2],
        [1, 4, 3],
        [1, 3, 5],
    ];
    let mesh = CollisionMesh::new(vertices, triangles, MeshPolicy::ConvexSolid).unwrap();
    let cut = CutCellGeometry::from_convex_mesh(&grid, &mesh, LIMIT).unwrap();
    let materials = MaterialPair::new(
        MaterialProperties::new(2., 0.002).unwrap(),
        MaterialProperties::new(1., 0.001).unwrap(),
    );
    let mut sim = Simulation::new_with_cut_cells(
        grid.clone(),
        materials,
        &vec![phase; grid.cell_len()],
        VoxelMaterialConfig {
            gravity: [1., 0., 0.],
            memory_limit: limit,
            pressure: PressureSettings {
                relative_residual: 1e-10,
                absolute_residual: 1e-12,
                divergence_limit: 1e-8,
                max_iterations: 2000,
            },
        },
        VoxelMaterialPhysics {
            periodic_axes: [periodic; 3],
            momentum_transport,
            ..Default::default()
        },
        backend,
        &cut,
    )
    .unwrap();
    if backend.is_cuda() {
        sim.enable_cuda_bulk(LIMIT).unwrap();
    }
    sim
}

fn same(a: &State, b: &State) {
    assert_eq!(a.geometry(), b.geometry());
    assert_eq!(a.time(), b.time());
    assert_eq!(a.generation(), b.generation());
    assert_eq!(a.pressure(), b.pressure());
    assert_eq!(a.liquid_fraction(), b.liquid_fraction());
    for axis in AXES {
        assert_eq!(a.velocity(axis), b.velocity(axis));
    }
}

fn nested() -> RefinedCutCells {
    RefinedCutCells::new(setup(10, PressureBackend::Multigrid, true, 1., LIMIT), 2, 0).unwrap()
}

fn rate(state: &State, axis: Axis, p: [usize; 3]) -> f64 {
    let i = state.geometry().face_index(axis, p).unwrap();
    state.velocity(axis)[i] * state.cut_cell_geometry().unwrap().open_areas(axis)[i]
}

fn check_interfaces(flow: &RefinedCutCells) {
    let report = flow.last_report().unwrap();
    let block = flow.block();
    let low = block.lower();
    let high = block.upper();
    let mut max_rate = 0_f64;
    for (d, axis) in AXES.into_iter().enumerate() {
        if !flow.fine().refinement_axes()[d] {
            continue;
        }
        let a = (d + 1) % 3;
        let b = (d + 2) % 3;
        for plane in [low[d], high[d]] {
            for u in low[a]..high[a] {
                for v in low[b]..high[b] {
                    let mut p = [0; 3];
                    p[d] = plane;
                    p[a] = u;
                    p[b] = v;
                    let parent = rate(flow.coarse(), axis, p);
                    max_rate = max_rate.max(parent.abs());
                    let mut fine = 0.;
                    for du in [0, 1] {
                        for dv in [0, 1] {
                            let mut q = std::array::from_fn(|c| 2 * (p[c] - low[c]));
                            q[a] += du;
                            q[b] += dv;
                            fine += rate(flow.fine(), axis, q);
                        }
                    }
                    assert!((parent - fine).abs() <= report.parent_flux_correction_m3_s + 1e-17);
                }
            }
        }
    }
    assert!(max_rate > 1e-8);
    assert!(report.interface_flux_error_m3_s < 1e-16);
    assert!(report.parent_flux_correction_m3_s < 1e-10);
}

#[test]
fn prescribed_flux_is_shared_and_outer_solution_is_unchanged() {
    let mut flow = nested();
    let mut original = setup(10, PressureBackend::Multigrid, true, 1., LIMIT);
    let block = flow.block();
    assert_eq!(block.lower(), [1; 3]);
    assert_eq!(block.fine_counts(), [16; 3]);
    assert_eq!(flow.fine().geometry().origin(), [0.1; 3]);
    assert_eq!(flow.fine().geometry().spacing(), [0.05; 3]);
    assert_eq!(flow.fine().periodic_axes(), [false; 3]);
    for _ in 0..3 {
        let r = flow.step(0.002, |_| false).unwrap();
        assert_eq!(r.feedback_max_m_s, None);
        assert_eq!(r.startup_passes, 0);
        original.step(r.coarse.dt, |_| false).unwrap();
        same(flow.coarse(), original.state());
        assert_eq!(
            (r.coarse.generation, r.coarse.time, r.coarse.dt),
            (r.fine.generation, r.fine.time, r.fine.dt)
        );
        assert!(r.fine.projection.actual_divergence_max < 1e-8);
        assert!(r.fine.solid_load.is_some());
        let expected = 2. * (0.8_f64.powi(3) - 4. / 3. * 0.145_f64.powi(3));
        assert!((r.fine.phase_masses[0] - expected).abs() < 1e-12);
        assert_eq!(r.fine.phase_masses[1], 0.);
        check_interfaces(&flow);
    }
}

#[test]
fn cancellation_during_growth_and_at_commit_preserves_both_histories() {
    let mut flow = nested();
    let mut reference = nested();
    for run in [&mut flow, &mut reference] {
        run.enable_adaptive_growth(4, 1e-12).unwrap();
        let r = run.step(0.002, |_| false).unwrap();
        assert!(r.boundary_discrepancy_m_s.iter().all(|&e| e > 1e-12));
    }
    let before = flow.allocated_bytes();
    for at in [Stage::Transport, Stage::BeforeCommit] {
        assert!(matches!(
            flow.step(0.002, |stage| stage == at),
            Err(Error::Cancelled)
        ));
        same(flow.coarse(), reference.coarse());
        same(flow.fine(), reference.fine());
        assert_eq!(flow.block(), reference.block());
        assert_eq!(flow.last_report().unwrap().fine.generation, 1);
        assert_eq!(flow.allocated_bytes(), before);
    }
    let r = flow.step(0.002, |_| false).unwrap();
    reference.step(0.002, |_| false).unwrap();
    same(flow.fine(), reference.fine());
    assert_eq!(flow.block().fine_counts(), [20; 3]);
    assert!(flow.allocated_bytes() > before);
    assert!(r.transfer_divergence_s_inv.unwrap() < 1e-8);
    assert_eq!(flow.fine().periodic_axes(), [true; 3]);
    assert_eq!(flow.fine().refinement_axes(), [false; 3]);
    assert_eq!(r.fine.generation, 2);
}

#[test]
fn sealed_hydrostatics_recovers_buoyancy_on_both_grids() {
    let mut flow = RefinedCutCells::new(
        setup(10, PressureBackend::Multigrid, false, 0., LIMIT),
        2,
        0,
    )
    .unwrap();
    flow.enable_adaptive_growth(4, 1e-6).unwrap();
    let volume = 4. / 3. * 0.145_f64.powi(3);
    for _ in 0..3 {
        let r = flow.step(0.002, |_| false).unwrap();
        for result in [r.coarse, r.fine] {
            let x = result.solid_load.unwrap().pressure.force_n[0];
            assert!((x + volume).abs() < 1e-8, "pressure {x}");
            assert!(result.projection.actual_divergence_max < 1e-8);
            assert_eq!(result.phase_masses[0], 0.);
        }
        assert!(r.transfer_divergence_s_inv.is_none());
    }
}

#[test]
fn full_extent_recovers_uniform_fine_solution() {
    let mut nested =
        RefinedCutCells::new(setup(8, PressureBackend::Multigrid, true, 1., LIMIT), 2, 0).unwrap();
    let mut uniform = setup(16, PressureBackend::Multigrid, true, 1., LIMIT);
    assert_eq!(nested.fine().refinement_axes(), [false; 3]);
    nested.enable_two_way();
    for _ in 0..2 {
        let r = nested.step(0.002, |_| false).unwrap();
        assert_eq!(r.startup_passes, 0);
        assert_eq!(r.feedback_max_m_s, None);
        let comparison = uniform.step(r.fine.dt, |_| false).unwrap();
        assert_eq!(r.fine.solid_load, comparison.solid_load);
        same(nested.fine(), uniform.state());
    }
}

#[test]
fn rejects_mixed_phases_bad_padding_and_insufficient_headroom() {
    let make = |f, limit| setup(10, PressureBackend::Multigrid, true, f, limit);
    assert!(matches!(
        RefinedCutCells::new(make(0.5, LIMIT), 2, 0),
        Err(Error::UnsupportedWallRefinement)
    ));
    let mut parent = make(1., LIMIT);
    assert_eq!(
        WallBlock::around(parent.state().cut_cell_geometry().unwrap(), 1),
        Err(Error::InvalidRefinementPadding)
    );
    parent.step(0.002, |_| false).unwrap();
    assert!(matches!(
        RefinedCutCells::new(parent, 2, 0),
        Err(Error::UnsupportedWallRefinement)
    ));
    let mut run = nested();
    assert!(matches!(
        run.enable_adaptive_growth(4, f64::NAN),
        Err(Error::InvalidRefinementTolerance)
    ));
    assert!(matches!(
        run.enable_adaptive_growth(1, 1.),
        Err(Error::InvalidRefinementPadding)
    ));
    let bytes = run.allocated_bytes();
    assert!(matches!(
        RefinedCutCells::new(make(1., bytes - 1), 2, 0),
        Err(Error::BufferLimit { .. })
    ));
    let mut tight = RefinedCutCells::new(make(1., bytes + 128 * 1024), 2, 0).unwrap();
    tight.enable_adaptive_growth(4, 1e-12).unwrap();
    tight.step(0.002, |_| false).unwrap();
    assert!(matches!(
        tight.step(0.002, |_| false),
        Err(Error::BufferLimit { .. })
            | Err(Error::RefinementGeometry(
                rheon::CutCellError::BufferLimit { .. }
            ))
    ));
    assert_eq!(tight.coarse().generation(), 1);
    assert_eq!(tight.fine().generation(), 1);
    run.enable_adaptive_growth(2, 1e-12).unwrap();
    assert_eq!(
        run.step(0.002, |_| false).unwrap().padding_limited,
        [true; 3]
    );
}

#[test]
#[ignore = "requires CUDA hardware and the cuda feature"]
fn nested_cuda_keeps_the_face_constraints_and_combined_budget() {
    let create = || setup(10, PressureBackend::CudaMultigrid, true, 1., LIMIT);
    let mut gpu = RefinedCutCells::new(create(), 2, LIMIT).unwrap();
    let bytes = gpu.device_array_bytes();
    assert!(matches!(
        RefinedCutCells::new(create(), 2, bytes - 1),
        Err(Error::BufferLimit { .. })
    ));
    let mut cpu = nested();
    for _ in 0..3 {
        let a = gpu.step(0.002, |_| false).unwrap();
        let b = cpu.step(0.002, |_| false).unwrap();
        check_interfaces(&gpu);
        let compare =
            |a: &[f64], b: &[f64]| assert!(a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-8));
        for axis in AXES {
            compare(gpu.fine().velocity(axis), cpu.fine().velocity(axis));
        }
        compare(
            gpu.fine().pressure().unwrap(),
            cpu.fine().pressure().unwrap(),
        );
        compare(
            &a.fine.solid_load.unwrap().viscosity.force_n,
            &b.fine.solid_load.unwrap().viscosity.force_n,
        );
    }
}

#[test]
#[ignore = "requires CUDA hardware and the cuda feature"]
fn cuda_growth_matches_cpu_and_reserves_the_old_block_until_commit() {
    let create = |backend, limit| {
        let parent = setup(16, backend, true, 1., LIMIT);
        let mut nested = RefinedCutCells::new(parent, 2, limit).unwrap();
        nested.enable_adaptive_growth(4, 1e-12).unwrap();
        nested
    };
    let mut gpu = create(PressureBackend::CudaMultigrid, LIMIT);
    let mut cpu = create(PressureBackend::Multigrid, 0);
    let initial = gpu.device_array_bytes();
    for step in 1..=3 {
        let a = gpu.step(0.002, |_| false).unwrap();
        let b = cpu.step(0.002, |_| false).unwrap();
        assert_eq!(gpu.block(), cpu.block());
        assert_eq!(gpu.block().lower(), if step == 1 { [3; 3] } else { [1; 3] });
        for report in [a, b] {
            assert_eq!(report.transfer_divergence_s_inv.is_some(), step == 2);
            assert!(report.transfer_divergence_s_inv.unwrap_or(0.) < 1e-8);
        }
        check_interfaces(&gpu);
        for axis in AXES {
            let actual = gpu.fine().velocity(axis);
            let expected = cpu.fine().velocity(axis);
            assert!(
                actual
                    .iter()
                    .zip(expected)
                    .all(|(x, y)| (x - y).abs() < 1e-8)
            );
        }
        let load = |r: rheon::voxel_material::RefinedStepReport| {
            r.fine.solid_load.unwrap().pressure.force_n[0]
        };
        assert!((load(a) - load(b)).abs() < 1e-8);
    }
    // Enough for the final pair, insufficient for two concurrent child grids.
    let mut tight = create(PressureBackend::CudaMultigrid, gpu.device_array_bytes());
    tight.step(0.002, |_| false).unwrap();
    let before = tight.last_report().unwrap();
    assert!(matches!(
        tight.step(0.002, |_| false),
        Err(Error::BufferLimit { .. })
    ));
    assert_eq!(tight.coarse().generation(), before.coarse.generation);
    assert_eq!(tight.fine().generation(), before.fine.generation);
    assert_eq!(tight.device_array_bytes(), initial);
    assert_eq!(tight.block().lower(), [3; 3]);
}

// Undo both projections on every covered interior X face, including
// partial apertures. The volume rates must agree even when the pressure
// gauges differ. The fixture has rho=2 and unit X acceleration.
fn check_predictor(flow: &RefinedCutCells, previous: Option<&[f64]>) {
    check_predictor_on(flow, previous, flow.block());
}

// After growth, compare the entire old overlap using the pressure
// actually accepted before the transition, including the cut faces.
fn check_predictor_on(flow: &RefinedCutCells, previous: Option<&[f64]>, region: WallBlock) {
    let c = flow.coarse();
    let f = flow.fine();
    let low = flow.block().lower();
    let begin = region.lower();
    let [nx, ny, nz] = region.upper();
    let [sx, sy, _] = region.fine_counts();
    let offset: [usize; 3] = std::array::from_fn(|d| 2 * (begin[d] - low[d]));
    let old_index =
        |[x, y, z]: [usize; 3]| x - offset[0] + sx * (y - offset[1] + sy * (z - offset[2]));
    let cg = c.geometry();
    let fg = f.geometry();
    let factor = flow.last_report().unwrap().fine.dt / (2. * cg.spacing()[0]);
    let delta = |q| {
        let i = fg.cell_index(q).unwrap();
        f.pressure().unwrap()[i] - previous.map_or(0., |p| p[old_index(q)])
    };
    let mapped = |p: [usize; 3]| {
        let Some(old) = previous else { return 0. };
        let mut head = 0.;
        let mut wet = 0;
        for i in 0..8 {
            let q = std::array::from_fn(|d| 2 * (p[d] - low[d]) + ((i >> d) & 1));
            let index = fg.cell_index(q).unwrap();
            if f.cut_cell_geometry().unwrap().fluid_volumes()[index] > 0. {
                let offset = cg.cell_position(p).unwrap()[0] - fg.cell_position(q).unwrap()[0];
                head += old[old_index(q)] + 2. * offset;
                wet += 1;
            }
        }
        assert!(wet > 0);
        head / f64::from(wet)
    };
    let corrected = |p| c.pressure().unwrap()[cg.cell_index(p).unwrap()] - mapped(p);
    let mut clipped = 0;
    for z in begin[2]..nz {
        for y in begin[1]..ny {
            for x in begin[0] + 1..nx {
                let face = [x, y, z];
                let i = cg.face_index(Axis::X, face).unwrap();
                let area = c.cut_cell_geometry().unwrap().open_areas(Axis::X)[i];
                if area == 0. {
                    continue;
                }
                if area < 0.99 * cg.spacing()[1] * cg.spacing()[2] {
                    clipped += 1;
                }
                let coarse = rate(c, Axis::X, face)
                    + area * factor * (corrected(face) - corrected([x - 1, y, z]));
                let mut fine = 0.;
                for j in 0..2 {
                    for k in 0..2 {
                        let q = [2 * (x - low[0]), 2 * (y - low[1]) + j, 2 * (z - low[2]) + k];
                        let index = fg.face_index(Axis::X, q).unwrap();
                        let aperture = f.cut_cell_geometry().unwrap().open_areas(Axis::X)[index];
                        fine += rate(f, Axis::X, q)
                            + aperture * 2. * factor * (delta(q) - delta([q[0] - 1, q[1], q[2]]));
                    }
                }
                assert!(
                    (fine - coarse).abs() < 1e-14 * area,
                    "{face:?} {fine} vs {coarse}"
                );
            }
        }
    }
    assert!(clipped > 0);
}

fn cancel_second_exchange(flow: &mut RefinedCutCells, dt: f64) {
    // Cancel in the second fine projection, after the second coarse flux
    // closure, before the final pressure solves.
    let mut closures = 0;
    let mut projecting = false;
    let result = flow.step(dt, |stage| {
        if stage == Stage::Transport && projecting {
            closures += 1;
            projecting = false;
        }
        if stage == Stage::Projection {
            projecting = true;
            return closures == 2;
        }
        false
    });
    assert!(matches!(result, Err(Error::Cancelled)));
}

#[test]
fn refreshed_predictor_uses_interval_pressure_and_retries_from_accepted_state() {
    let make = || {
        let sim = setup_method(
            10,
            PressureBackend::Multigrid,
            true,
            1.,
            LIMIT,
            MomentumTransport::Incremental,
        );
        let mut flow = RefinedCutCells::new(sim, 2, 0).unwrap();
        flow.enable_two_way();
        flow.step(0.002, |_| false).unwrap();
        let steady = flow.step(0.002_f64.next_down(), |_| false).unwrap();
        assert_eq!((steady.startup_passes, steady.refresh_passes), (0, 0));
        flow
    };
    let mut flow = make();
    let mut clean = make();
    let mut lagged = make();
    let mut single = make();
    lagged.enable_two_way_with_passes(2, 0);
    single.enable_two_way_with_passes(2, 1);
    let dt = 0.0002;
    cancel_second_exchange(&mut flow, dt);
    same(flow.coarse(), clean.coarse());
    same(flow.fine(), clean.fine());
    assert_eq!(flow.last_report().unwrap().fine.generation, 2);
    assert_eq!(flow.last_report().unwrap().refresh_passes, 0);
    let old = flow.fine().pressure().unwrap().to_vec();
    for (run, count) in [
        (&mut lagged, 0),
        (&mut single, 1),
        (&mut clean, 2),
        (&mut flow, 2),
    ] {
        let report = run.step(dt, |_| false).unwrap();
        assert_eq!((report.startup_passes, report.refresh_passes), (0, count));
        assert_eq!(report.fine.dt, dt);
        assert_eq!(report.coarse.generation, 3);
        assert_eq!(report.fine.generation, 3);
        check_interfaces(run);
    }
    same(flow.coarse(), clean.coarse());
    same(flow.fine(), clean.fine());
    check_predictor(&lagged, Some(&old));
    check_predictor(&single, lagged.fine().pressure());
    check_predictor(&flow, single.fine().pressure());
    assert_eq!(flow.step(dt, |_| false).unwrap().refresh_passes, 0);
    assert_eq!(flow.step(0.002, |_| false).unwrap().refresh_passes, 2);
}

#[test]
fn cancelled_startup_recomputes_from_rest() {
    let mut flow = nested();
    let mut clean = nested();
    for f in [&mut flow, &mut clean] {
        f.enable_two_way();
    }
    let bytes = flow.allocated_bytes();
    cancel_second_exchange(&mut flow, 0.003);
    same(flow.coarse(), clean.coarse());
    same(flow.fine(), clean.fine());
    assert!(flow.last_report().is_none());
    assert!(matches!(
        flow.step(0.001, |s| s == Stage::BeforeCommit),
        Err(Error::Cancelled)
    ));
    same(flow.coarse(), clean.coarse());
    same(flow.fine(), clean.fine());
    assert!(flow.last_report().is_none());
    let r = flow.step(0.002, |_| false).unwrap();
    clean.step(0.002, |_| false).unwrap();
    assert_eq!(r.startup_passes, 2);
    assert_eq!(flow.allocated_bytes(), bytes);
    same(flow.coarse(), clean.coarse());
    same(flow.fine(), clean.fine());
}

#[test]
fn fine_predictor_changes_exterior_pressure_and_velocity() {
    for mode in [
        MomentumTransport::Incremental,
        MomentumTransport::Centered,
        MomentumTransport::DonorCell,
    ] {
        let make = || {
            RefinedCutCells::new(
                setup_method(10, PressureBackend::Multigrid, true, 1., LIMIT, mode),
                2,
                0,
            )
            .unwrap()
        };
        let mut flow = make();
        let mut baseline = make();
        let bytes = flow.allocated_bytes();
        // Keep accepted pressure as the input after startup here.
        flow.enable_two_way_with_passes(2, 0);
        // A separate solve with one fewer exchange recovers exactly the
        // pressure supplied by the last provisional projection. Audit the
        // covered face identity independently at every pass count.
        let mut lagged = make();
        lagged.enable_two_way_with_startup(0);
        let mut single = make();
        single.enable_two_way_with_startup(1);
        for (f, passes) in [(&mut lagged, 0), (&mut single, 1)] {
            let r = f.step(0.002, |_| false).unwrap();
            assert_eq!(r.startup_passes, passes);
        }
        check_predictor(&lagged, None);
        check_predictor(&single, lagged.fine().pressure());
        // x=0 is the physical periodic seam, entirely outside the block.
        let exterior = |s: &State| {
            let g = s.geometry();
            let p = s.pressure().unwrap();
            (
                s.velocity(Axis::X)[g.face_index(Axis::X, [0, 5, 5]).unwrap()],
                p[g.cell_index([0, 5, 5]).unwrap()] - p[g.cell_index([9, 5, 5]).unwrap()],
            )
        };
        for dt in [0.002, 0.001, 0.0015] {
            let old = flow.fine().pressure().map(<[f64]>::to_vec);
            let r = flow.step(dt, |_| false).unwrap();
            baseline.step(r.fine.dt, |_| false).unwrap();
            assert_eq!(r.startup_passes, if old.is_none() { 2 } else { 0 });
            if old.is_none() {
                for grid in [r.coarse, r.fine] {
                    assert_eq!(
                        (grid.interval_start, grid.time, grid.generation),
                        (0., dt, 1)
                    );
                    assert_eq!(grid.solid_load.unwrap().viscosity.force_n, [0.; 3]);
                }
            }
            assert!(r.feedback_max_m_s.is_some());
            assert_eq!(flow.allocated_bytes(), bytes);
            check_interfaces(&flow);
            check_predictor(&flow, old.as_deref().or_else(|| single.fine().pressure()));
            let a = exterior(flow.coarse());
            let b = exterior(baseline.coarse());
            assert!(
                (a.0 - b.0).abs() > 1e-9 && (a.1 - b.1).abs() > 1e-7,
                "{mode:?} {a:?} {b:?}"
            );
        }
        assert!(flow.last_report().unwrap().feedback_max_m_s.unwrap() > 1e-8);
    }
}

#[test]
fn coupled_gas_preserves_hydrostatic_head_and_buoyancy() {
    for mode in [MomentumTransport::Centered, MomentumTransport::Incremental] {
        let parent = setup_method(10, PressureBackend::Multigrid, false, 0., LIMIT, mode);
        let mut flow = RefinedCutCells::new(parent, 2, 0).unwrap();
        flow.enable_two_way();
        for _ in 0..3 {
            let r = flow.step(0.002, |_| false).unwrap();
            for grid in [flow.coarse(), flow.fine()] {
                let h = grid.geometry().spacing()[0];
                let pressure = grid.pressure().unwrap();
                let origin = pressure[0];
                for (i, &v) in grid
                    .cut_cell_geometry()
                    .unwrap()
                    .fluid_volumes()
                    .iter()
                    .enumerate()
                {
                    if v > 0. {
                        let x = i % grid.geometry().counts()[0];
                        assert!((pressure[i] - origin - h * x as f64).abs() < 1e-8);
                    }
                }
                for axis in AXES {
                    assert!(grid.velocity(axis).iter().all(|u| u.abs() < 1e-10));
                }
            }
            for result in [r.coarse, r.fine] {
                let x = result.solid_load.unwrap().pressure.force_n[0];
                assert!((x + 4. / 3. * 0.145_f64.powi(3)).abs() < 1e-8);
            }
        }
    }
}

#[test]
fn coupled_growth_preserves_pressure_history_and_rolls_back_both_grids() {
    let make = || {
        let sim = setup_method(
            16,
            PressureBackend::Multigrid,
            true,
            1.,
            LIMIT,
            MomentumTransport::Incremental,
        );
        let mut flow = RefinedCutCells::new(sim, 2, 0).unwrap();
        // Isolate the transferred pressure itself before any refresh.
        flow.enable_two_way_with_passes(2, 0);
        flow.enable_adaptive_growth(4, 1e-12).unwrap();
        flow.step(0.002, |_| false).unwrap();
        flow
    };
    let mut flow = make();
    let mut reference = make();
    for at in [Stage::Projection, Stage::BeforeCommit] {
        assert!(matches!(
            flow.step(0.002, |s| s == at),
            Err(Error::Cancelled)
        ));
        same(flow.coarse(), reference.coarse());
        same(flow.fine(), reference.fine());
        assert_eq!(flow.block(), reference.block());
        assert_eq!(flow.last_report().unwrap().fine.generation, 1);
    }
    let previous = flow.block();
    let history = flow.fine().pressure().unwrap().to_vec();
    assert!(
        flow.last_report()
            .unwrap()
            .transfer_momentum_change_ns
            .is_none()
    );
    let r = flow.step(0.002, |_| false).unwrap();
    reference.step(0.002, |_| false).unwrap();
    assert!(r.transfer_divergence_s_inv.unwrap() < 1e-8);
    assert_eq!(flow.block().lower(), [1; 3]);
    check_predictor_on(&flow, Some(&history), previous);
    assert!(
        r.transfer_momentum_change_ns
            .unwrap()
            .iter()
            .all(|v| v.abs() < 1e-16)
    );
    check_interfaces(&flow);
    same(flow.coarse(), reference.coarse());
    same(flow.fine(), reference.fine());
    let old = flow.fine().pressure().unwrap().to_vec();
    flow.step(0.002, |_| false).unwrap();
    check_predictor(&flow, Some(&old));
}

#[test]
fn shared_viscosity_preserves_viscous_hydrostatic_rest() {
    for method in [MomentumTransport::Incremental, MomentumTransport::Centered] {
        let parent = setup_method(10, PressureBackend::Multigrid, false, 0., LIMIT, method);
        let mut flow = RefinedCutCells::new(parent, 2, 0).unwrap();
        flow.enable_two_way_with_pressure_passes(2, 2, 2);
        flow.enable_viscous_coupling().unwrap();
        for dt in [0.002, 0.002, 0.0005] {
            let step = flow.step(dt, |_| false).unwrap();
            let viscous = step.interface_viscosity.unwrap();
            assert!(viscous.dissipation_w < 1e-18);
            assert!(viscous.prescribed_work_j.abs() < 1e-18);
            assert!(viscous.impulse_into_fine_ns.iter().all(|i| i.abs() < 1e-12));
            assert!(step.coarse.solid_load.is_none());
            let force = step.fine.solid_load.unwrap().pressure.force_n;
            assert!((force[0] + 4. / 3. * 0.145_f64.powi(3)).abs() < 1e-8);
            for state in [flow.coarse(), flow.fine()] {
                for axis in AXES {
                    assert!(state.velocity(axis).iter().all(|v| v.abs() < 1e-10));
                }
            }
        }
    }
}
