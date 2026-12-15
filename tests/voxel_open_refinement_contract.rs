//! Physical inlet and outlet balances for partially and fully refined cut-cell domains.
use rheon::{
    Axis, CollisionMesh, CutCellGeometry, GridGeometry, MeshPolicy, PressureSettings,
    voxel_material::{
        Inflow, MaterialPair, MaterialProperties, MomentumTransport, OpenBoundaries, OpenExchange,
        OpenFace, PressureBackend, RefinedCutCells, RefinedStepReport, VoxelMaterialConfig,
        VoxelMaterialError as Error, VoxelMaterialPhysics, VoxelMaterialSimulation as Simulation,
        VoxelMaterialStage as Stage, VoxelMaterialState as State,
    },
};

const LIMIT: usize = 128 << 20;
const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];

const SPEED: f64 = 0.137;
const DT: f64 = 0.0015;

#[path = "voxel_open_refinement_contract/adjoint.rs"]
mod adjoint;
#[path = "voxel_open_refinement_contract/balanced.rs"]
mod balanced;
#[path = "voxel_open_refinement_contract/momentum.rs"]
mod momentum;
#[path = "voxel_open_refinement_contract/ramp.rs"]
mod ramp;

fn reservoir(phase: f64) -> Inflow {
    Inflow {
        liquid_fraction: phase,
        temperature_kelvin: 300.,
    }
}

fn pressure(phase: f64, pressure_pa: f64) -> Option<OpenFace> {
    Some(OpenFace::Pressure {
        pressure_pa,
        inflow: reservoir(phase),
    })
}

fn channel(phase: f64) -> OpenBoundaries {
    let mut faces = OpenBoundaries::default();
    faces.0[0] = [
        Some(OpenFace::VelocityInlet {
            speed_m_s: SPEED,
            inflow: reservoir(phase),
        }),
        pressure(phase, 0.),
    ];
    faces
}

fn setup(
    n: [u64; 3],
    phase: f64,
    open_boundaries: OpenBoundaries,
    backend: PressureBackend,
) -> Simulation {
    setup_method(n, phase, open_boundaries, backend, false)
}

fn setup_method(
    n: [u64; 3],
    phase: f64,
    open_boundaries: OpenBoundaries,
    backend: PressureBackend,
    subcycled: bool,
) -> Simulation {
    let cut = octahedron(n, [0.5; 3]);
    simulation(&cut, phase, open_boundaries, backend, subcycled, [0.; 3])
}

fn octahedron(n: [u64; 3], center: [f64; 3]) -> CutCellGeometry {
    let grid = GridGeometry::new(n, n.map(|v| 1. / v as f64), [0.; 3]).unwrap();
    let mut vertices = Vec::new();
    for d in 0..3 {
        for sign in [-1., 1.] {
            let mut p = center;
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
    CutCellGeometry::from_convex_mesh(&grid, &mesh, LIMIT).unwrap()
}

fn simulation(
    cut: &CutCellGeometry,
    phase: f64,
    open_boundaries: OpenBoundaries,
    backend: PressureBackend,
    subcycled: bool,
    gravity: [f64; 3],
) -> Simulation {
    let grid = cut.geometry();
    let materials = MaterialPair::new(
        MaterialProperties::new(2., 0.002).unwrap(),
        MaterialProperties::new(1., 0.001).unwrap(),
    );
    let constructor = if subcycled {
        Simulation::new_with_subcycled_cut_cells
    } else {
        Simulation::new_with_cut_cells
    };
    let mut sim = constructor(
        grid.clone(),
        materials,
        &vec![phase; grid.cell_len()],
        VoxelMaterialConfig {
            gravity,
            memory_limit: LIMIT,
            pressure: PressureSettings {
                relative_residual: 1e-10,
                absolute_residual: 1e-12,
                divergence_limit: 1e-8,
                max_iterations: 2000,
            },
        },
        VoxelMaterialPhysics {
            open_boundaries,
            momentum_transport: if subcycled {
                MomentumTransport::DonorCell
            } else {
                MomentumTransport::Centered
            },
            ..Default::default()
        },
        backend,
        cut,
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

fn make(
    n: [u64; 3],
    phase: f64,
    faces: OpenBoundaries,
    backend: PressureBackend,
) -> RefinedCutCells {
    RefinedCutCells::new(setup(n, phase, faces, backend), 2, LIMIT).unwrap()
}

// Integrate the signed X volume rate through a plane entirely in the fluid.
fn rate(state: &State, x: usize) -> f64 {
    let grid = state.geometry();
    let mut q = 0.;
    let [_, ny, nz] = grid.counts();
    for z in 0..nz {
        for y in 0..ny {
            let i = grid.face_index(Axis::X, [x, y, z]).unwrap();
            let area = state.cut_cell_geometry().unwrap().open_areas(Axis::X)[i];
            q += state.velocity(Axis::X)[i] * area;
        }
    }
    q
}

// m_dot * u measured on physical tiles just before transport. This
// independently checks the split outlet where the two grids predict
// different speed distributions despite matching integrated volume.
fn outlet_momentum_rate(flow: &RefinedCutCells) -> f64 {
    let mut result = 0.;
    for (grid, coarse) in [(flow.coarse(), true), (flow.fine(), false)] {
        let [nx, ny, nz] = grid.geometry().counts();
        for z in 0..nz {
            for y in 0..ny {
                if coarse && (2..10).contains(&y) && (2..10).contains(&z) {
                    continue;
                }
                let i = grid.geometry().face_index(Axis::X, [nx, y, z]).unwrap();
                let u = grid.velocity(Axis::X)[i];
                assert!(u > 0.);
                result += 2. * u * u / ((ny * nz) as f64) * if coarse { 1. } else { 4. / 9. };
            }
        }
    }
    result
}

fn channel_budget(r: &RefinedStepReport) {
    let [inlet, outlet] = r.composite_open_exchange[0];
    let dt = r.fine.dt;
    assert!((inlet.volume_in_m3[0] - dt * SPEED).abs() < 1e-15);
    assert_eq!(inlet.volume_in_m3[1], 0.);
    assert_eq!(inlet.volume_out_m3, [0.; 2]);
    assert!((inlet.momentum_in_kg_m_s[0] - 2. * dt * SPEED * SPEED).abs() < 1e-15);
    assert!((outlet.volume_out_m3[0] - dt * SPEED).abs() < 1e-14);
    assert_eq!(outlet.volume_out_m3[1], 0.);
    assert_eq!(outlet.volume_in_m3, [0.; 2]);
    assert_eq!(
        r.composite_open_exchange[1..],
        [[OpenExchange::default(); 2]; 2]
    );
    assert!(r.interface_flux_error_m3_s < 1e-15);
    assert!(r.fine.projection.actual_divergence_max < 1e-8);
}

#[test]
fn interior_block_receives_initial_inlet_flow_and_preserves_parent() {
    let n = [12; 3];
    let mut uniform = setup(n, 1., channel(1.), PressureBackend::Multigrid);
    let mut flow = make(n, 1., channel(1.), PressureBackend::Multigrid);
    assert_eq!(flow.fine().refinement_axes(), [true; 3]);
    assert!(flow.fine().open_boundaries().is_empty());
    assert_eq!(flow.fine().time(), 0.);
    assert_eq!(flow.fine().pressure(), None);
    let low = flow.block().lower();
    let high = flow.block().upper();
    let mut sum = 0.;
    let g = flow.coarse().geometry();
    for z in low[2]..high[2] {
        for y in low[1]..high[1] {
            let i = g.face_index(Axis::X, [low[0], y, z]).unwrap();
            sum += flow.coarse().velocity(Axis::X)[i] / 144.;
        }
    }
    assert!(sum > 0.001);
    assert!((sum - rate(flow.fine(), 0)).abs() < 1e-10);
    for _ in 0..2 {
        let r = flow.step(DT, |_| false).unwrap();
        uniform.step(DT, |_| false).unwrap();
        same(flow.coarse(), uniform.state());
        assert_eq!(r.composite_open_exchange, r.coarse.transport.open_exchange);
        channel_budget(&r);
    }
}

#[test]
fn fine_open_footprint_replaces_the_same_coarse_tiles() {
    let faces = channel(1.);
    let mut flow = make([8, 12, 12], 1., faces, PressureBackend::Multigrid);
    assert_eq!(flow.fine().open_boundaries(), faces);
    assert_eq!(flow.fine().refinement_axes(), [false, true, true]);
    flow.enable_two_way();
    for i in 0..3 {
        let expected = outlet_momentum_rate(&flow);
        let r = flow.step(DT, |_| false).unwrap();
        assert_eq!(r.startup_passes, if i == 0 { 2 } else { 0 });
        channel_budget(&r);
        let inlet = r.fine.transport.open_exchange[0][0];
        let outlet = r.composite_open_exchange[0][1].momentum_out_kg_m_s[0];
        let parent_only = r.coarse.transport.open_exchange[0][1].momentum_out_kg_m_s[0];
        assert!((outlet - r.fine.dt * expected).abs() < 1e-13);
        if i == 0 {
            // Both inlet integrals agree. This first outlet sample
            // distinguishes a composite sum from returning the parent.
            assert!((outlet - parent_only).abs() > 1e-11);
        }
        assert!(
            (inlet.volume_in_m3[0] - r.fine.dt * SPEED * (8. / 12.) * (8. / 12.)).abs() < 1e-15
        );
        assert!((rate(flow.fine(), 0) - SPEED * 4. / 9.).abs() < 1e-14);
    }
}

#[test]
#[ignore = "requires CUDA hardware and the cuda feature"]
fn subcycled_open_ledger_matches_boundary_fluxes_on_cpu_and_cuda() {
    let speed = 120. * SPEED;
    let mut faces = channel(1.);
    faces.0[0][0] = Some(OpenFace::VelocityInlet {
        speed_m_s: speed,
        inflow: reservoir(1.),
    });
    for backend in [PressureBackend::Multigrid, PressureBackend::CudaMultigrid] {
        let parent = setup_method([8, 12, 12], 1., faces, backend, true);
        let mut flow = RefinedCutCells::new(parent, 2, LIMIT).unwrap();
        let expected = outlet_momentum_rate(&flow);
        let r = flow.step(5. * DT, |_| false).unwrap();
        let [inlet, outlet] = r.composite_open_exchange[0];
        assert!(r.fine.transport.phase_substeps > 1);
        assert!((inlet.volume_in_m3[0] - r.fine.dt * speed).abs() < 1e-14);
        assert!((outlet.momentum_out_kg_m_s[0] - r.fine.dt * expected).abs() < 1e-11);
    }
}

#[test]
fn imposed_pressure_accelerates_gas_and_backflow_keeps_its_composition() {
    let mut faces = OpenBoundaries::default();
    faces.0[0] = [pressure(0., 0.), pressure(0., 2.)];
    let mut flow = make([8, 12, 12], 0., faces, PressureBackend::Multigrid);
    flow.enable_two_way();
    let first = flow.step(DT, |_| false).unwrap();
    assert_eq!(
        first.composite_open_exchange,
        [[OpenExchange::default(); 2]; 3]
    );
    let second = flow.step(DT, |_| false).unwrap();
    let [outlet, inlet] = second.composite_open_exchange[0];
    assert!(inlet.volume_in_m3[1] > 0.);
    assert_eq!(inlet.volume_in_m3[0], 0.);
    assert!(inlet.momentum_in_kg_m_s[0] < 0.);
    assert!((inlet.volume_in_m3[1] - outlet.volume_out_m3[1]).abs() < 1e-14);
    assert!(rate(flow.fine(), 0) < 0.);
    assert!(flow.fine().liquid_fraction().iter().all(|&f| f == 0.));
}

#[test]
fn mixed_pressure_reservoir_is_rejected_and_inlets_keep_a_pressure_anchor() {
    let mut faces = channel(1.);
    faces.0[0][1] = pressure(0., 0.);
    let bad = setup([12; 3], 1., faces, PressureBackend::Multigrid);
    assert!(matches!(
        RefinedCutCells::new(bad, 2, 0),
        Err(Error::UnsupportedWallRefinement)
    ));
    faces.0[0][1] = None;
    faces.0[1][0] = pressure(1., 0.);
    let mut turn = make([8, 12, 12], 1., faces, PressureBackend::Multigrid);
    assert_eq!(turn.fine().refinement_axes(), [false, false, true]);
    assert_eq!(turn.fine().open_boundaries(), faces);
    let r = turn.step(DT, |_| false).unwrap();
    assert!((r.composite_open_exchange[0][0].volume_in_m3[0] - SPEED * r.fine.dt).abs() < 1e-15);
    assert!((r.composite_open_exchange[1][0].volume_out_m3[0] - SPEED * r.fine.dt).abs() < 1e-14);
}

#[test]
fn full_open_domain_matches_the_uniform_velocity_and_physical_ledger() {
    let mut flow = make([8; 3], 1., channel(1.), PressureBackend::Multigrid);
    let mut uniform = setup([16; 3], 1., channel(1.), PressureBackend::Multigrid);
    flow.enable_two_way();
    same(flow.fine(), uniform.state());
    for _ in 0..2 {
        let r = flow.step(DT, |_| false).unwrap();
        let expected = uniform.step(DT, |_| false).unwrap();
        assert_eq!(r.startup_passes, 0);
        assert_eq!(r.composite_open_exchange, expected.transport.open_exchange);
        same(flow.fine(), uniform.state());
        channel_budget(&r);
    }
}

fn growing(backend: PressureBackend) -> RefinedCutCells {
    let mut flow = make([10, 16, 16], 1., channel(1.), backend);
    flow.enable_adaptive_growth(6, 1e-12).unwrap();
    flow.enable_two_way();
    flow
}

#[test]
fn rollback_during_growth_preserves_the_grid_and_open_reservoirs() {
    let mut flow = growing(PressureBackend::Multigrid);
    let mut fresh = growing(PressureBackend::Multigrid);
    for run in [&mut flow, &mut fresh] {
        assert_eq!(run.fine().refinement_axes(), [true; 3]);
        assert!(run.fine().open_boundaries().is_empty());
        let r = run.step(DT, |_| false).unwrap();
        channel_budget(&r);
    }
    for at in [Stage::Transport, Stage::BeforeCommit] {
        assert!(matches!(
            flow.step(DT, |stage| stage == at),
            Err(Error::Cancelled)
        ));
        same(flow.coarse(), fresh.coarse());
        same(flow.fine(), fresh.fine());
        assert_eq!(flow.block(), fresh.block());
        assert_eq!(
            flow.last_report().unwrap().composite_open_exchange,
            fresh.last_report().unwrap().composite_open_exchange
        );
        assert!(flow.fine().open_boundaries().is_empty());
    }
    for axes in [[false, true, true], [false; 3]] {
        let r = flow.step(DT, |_| false).unwrap();
        let compare = fresh.step(DT, |_| false).unwrap();
        assert_eq!(flow.fine().refinement_axes(), axes);
        assert_eq!(flow.fine().open_boundaries(), channel(1.));
        assert!(r.transfer_divergence_s_inv.unwrap() < 1e-8);
        assert_eq!(r.composite_open_exchange, compare.composite_open_exchange);
        assert_eq!(r.startup_passes, 0);
        channel_budget(&r);
        same(flow.coarse(), fresh.coarse());
        same(flow.fine(), fresh.fine());
    }
}

#[test]
#[ignore = "requires CUDA hardware and the cuda feature"]
fn open_cut_flow_agrees_on_cpu_and_cuda_through_growth() {
    let mut cpu = growing(PressureBackend::Multigrid);
    let mut gpu = growing(PressureBackend::CudaMultigrid);
    for _ in 0..3 {
        let a = cpu.step(DT, |_| false).unwrap();
        let b = gpu.step(DT, |_| false).unwrap();
        channel_budget(&a);
        channel_budget(&b);
        assert_eq!(cpu.block(), gpu.block());
        let close = |x: &[f64], y: &[f64]| {
            assert_eq!(x.len(), y.len());
            let error = x
                .iter()
                .zip(y)
                .fold(0_f64, |max, (a, b)| max.max((a - b).abs()));
            assert!(error < 1e-8, "{error}");
        };
        for (x, y) in [(cpu.coarse(), gpu.coarse()), (cpu.fine(), gpu.fine())] {
            close(x.pressure().unwrap(), y.pressure().unwrap());
            for axis in AXES {
                close(x.velocity(axis), y.velocity(axis));
            }
        }
        close(
            &a.composite_open_exchange[0][1].momentum_out_kg_m_s,
            &b.composite_open_exchange[0][1].momentum_out_kg_m_s,
        );
        close(
            &a.fine.solid_load.unwrap().pressure.force_n,
            &b.fine.solid_load.unwrap().pressure.force_n,
        );
    }
}

#[test]
fn shared_viscosity_requires_shared_transport_and_leaves_full_coverage_independent() {
    let mut flow = make([8; 3], 1., channel(1.), PressureBackend::Multigrid);
    assert!(matches!(
        flow.enable_viscous_coupling(),
        Err(Error::UnsupportedWallRefinement)
    ));
    flow.enable_two_way_with_independent_advection(2, 2);
    assert!(matches!(
        flow.enable_viscous_coupling(),
        Err(Error::UnsupportedWallRefinement)
    ));
    flow.enable_two_way();
    flow.enable_viscous_coupling().unwrap();
    let r = flow.step(DT, |_| false).unwrap();
    assert!(r.interface_viscosity.is_none());
    assert!(r.coarse.solid_load.is_some());
    let mut uniform = setup([16; 3], 1., channel(1.), PressureBackend::Multigrid);
    uniform.step(DT, |_| false).unwrap();
    same(flow.fine(), uniform.state());
}

fn open_viscosity(backend: PressureBackend) -> RefinedCutCells {
    let mut flow = growing(backend);
    flow.enable_two_way_with_pressure_passes(2, 2, 2);
    flow.enable_viscous_coupling().unwrap();
    let mut control = growing(backend);
    control.enable_two_way_with_pressure_passes(2, 2, 2);
    control.enable_viscous_coupling().unwrap();
    for axes in [[true; 3], [false, true, true], [false; 3]] {
        let expected = control.step(DT, |_| false).unwrap();
        if axes == [false, true, true] {
            let block = flow.block();
            let old = flow.last_report().unwrap().interface_viscosity.unwrap();
            for at in [Stage::Viscosity, Stage::BeforeCommit] {
                assert!(matches!(flow.step(DT, |s| s == at), Err(Error::Cancelled)));
                assert_eq!(flow.block(), block);
                let current = flow.last_report().unwrap().interface_viscosity.unwrap();
                assert_eq!(old.kinetic_after_j, current.kinetic_after_j);
                assert_eq!(old.impulse_into_fine_ns, current.impulse_into_fine_ns);
            }
        }
        let r = flow.step(DT, |_| false).unwrap();
        same(flow.fine(), control.fine());
        same(flow.coarse(), control.coarse());
        assert_eq!(flow.fine().refinement_axes(), axes);
        channel_budget(&r);
        assert_eq!(r.composite_open_exchange, expected.composite_open_exchange);
        assert_eq!(r.coarse.solid_load.is_none(), axes.contains(&true));
        assert!(r.fine.solid_load.is_some());
        assert_eq!(r.interface_viscosity.is_some(), axes.contains(&true));
        if let Some(stress) = r.interface_viscosity {
            assert!(stress.dissipation_w >= stress.shear_dissipation_w);
            assert!(stress.shear_dissipation_w > 0.);
            assert!(
                stress.kinetic_after_j - stress.kinetic_before_j - stress.prescribed_work_j
                    <= stress.arithmetic_budget_j
            );
            assert!(stress.work_error_w <= stress.work_budget_w);
            assert!(stress.identity_error_j <= stress.arithmetic_budget_j);
            assert!(stress.spectral_bound_s_inv * DT <= 1.);
            assert!(r.coarse.viscosity.cut_wall_shear.is_none());
            assert!(r.fine.viscosity.cut_wall_shear.is_some());
            assert_eq!(
                stress.impulse_into_fine_ns,
                expected.interface_viscosity.unwrap().impulse_into_fine_ns
            );
        }
    }
    flow
}

#[test]
fn shared_stress_and_open_budgets_survive_growth_and_retries() {
    open_viscosity(PressureBackend::Multigrid);
}

#[test]
#[ignore = "requires CUDA and a device"]
fn shared_stress_matches_cuda_through_open_growth() {
    let cpu = open_viscosity(PressureBackend::Multigrid);
    let gpu = open_viscosity(PressureBackend::CudaMultigrid);
    for (a, b) in [(cpu.coarse(), gpu.coarse()), (cpu.fine(), gpu.fine())] {
        let compare = |x: &[f64], y: &[f64]| {
            assert_eq!(x.len(), y.len());
            assert!(x.iter().zip(y).all(|(p, q)| (p - q).abs() < 1e-8));
        };
        compare(a.pressure().unwrap(), b.pressure().unwrap());
        for axis in AXES {
            compare(a.velocity(axis), b.velocity(axis));
        }
    }
}

#[test]
fn coupled_inlet_requires_shared_transport_and_skips_unneeded_passes() {
    let partial = [8, 12, 12];
    let mut flow = make(partial, 1., channel(1.), PressureBackend::Multigrid);
    let rejected = |f: &mut RefinedCutCells| {
        assert!(matches!(
            f.initialize_coupled_inlet(|_| false),
            Err(Error::UnsupportedWallRefinement)
        ))
    };
    rejected(&mut flow);
    flow.enable_two_way_with_independent_advection(2, 2);
    rejected(&mut flow);
    let mut faces = channel(1.);
    faces.0[0][0] = pressure(1., 1.);
    let mut no_inlet = make(partial, 1., faces, PressureBackend::Multigrid);
    no_inlet.enable_two_way();
    rejected(&mut no_inlet);
    for (n, passes) in [(partial, 0), ([8; 3], 2)] {
        let mut f = make(n, 1., channel(1.), PressureBackend::Multigrid);
        let control = make(n, 1., channel(1.), PressureBackend::Multigrid);
        f.enable_two_way_with_startup(passes);
        assert_eq!(f.initialize_coupled_inlet(|_| false).unwrap(), 0);
        same(f.coarse(), control.coarse());
        same(f.fine(), control.fine());
    }
    flow.enable_two_way_with_startup(1);
    assert_eq!(flow.initialize_coupled_inlet(|_| false).unwrap(), 1);
}

#[cfg(not(target_arch = "wasm32"))]
mod coupled_inlet {
    use super::*;

    fn inlet_bracket(backend: PressureBackend, outlet: f64, gravity: [f64; 3]) -> RefinedCutCells {
        use rheon::mesh_import::{MeshPlacement, import_mesh};
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("examples/scenes/cut-bracket.obj");
        let data = import_mesh(&path, MeshPlacement::default()).unwrap();
        let mesh =
            CollisionMesh::new(data.vertices, data.triangles, MeshPolicy::TwoSidedSurface).unwrap();
        let grid = GridGeometry::new([12; 3], [1. / 12.; 3], [0.; 3]).unwrap();
        let cut = CutCellGeometry::from_closed_mesh(&grid, &mesh, LIMIT).unwrap();
        let mut faces = channel(1.);
        faces.0[0][1] = pressure(1., outlet);
        let parent = simulation(&cut, 1., faces, backend, false, gravity);
        let mut flow = RefinedCutCells::new(parent, 2, LIMIT).unwrap();
        assert_eq!(flow.fine().refinement_axes(), [false, false, true]);
        flow.enable_two_way();
        flow
    }

    fn speed_difference(a: &State, b: &State) -> f64 {
        AXES.into_iter()
            .flat_map(|axis| {
                a.velocity(axis)
                    .iter()
                    .zip(b.velocity(axis))
                    .map(|(u, v)| (u - v).abs())
            })
            .fold(0., f64::max)
    }

    fn initialize_bracket(flow: &mut RefinedCutCells) {
        assert_eq!(flow.initialize_coupled_inlet(|_| false).unwrap(), 2);
        assert!(flow.last_report().is_none());
        for state in [flow.coarse(), flow.fine()] {
            assert_eq!((state.generation(), state.time()), (0, 0.));
            assert!(state.pressure().is_none());
        }
        assert!((rate(flow.coarse(), 0) - SPEED).abs() < 1e-13);
        assert!((rate(flow.coarse(), 12) - SPEED).abs() < 1e-9);
    }

    #[test]
    fn retries_preserve_the_bracket_and_start_at_zero_time() {
        let mut flow = inlet_bracket(PressureBackend::Multigrid, 0., [0.; 3]);
        let mut fresh = inlet_bracket(PressureBackend::Multigrid, 0., [0.; 3]);
        for at in [Stage::Projection, Stage::BeforeCommit] {
            assert!(matches!(
                flow.initialize_coupled_inlet(|s| s == at),
                Err(Error::Cancelled)
            ));
            same(flow.coarse(), fresh.coarse());
            same(flow.fine(), fresh.fine());
            assert!(flow.last_report().is_none());
        }
        initialize_bracket(&mut flow);
        assert!(speed_difference(flow.coarse(), fresh.coarse()) > 1e-8);
        assert!(speed_difference(flow.fine(), fresh.fine()) > 1e-8);
        initialize_bracket(&mut fresh);
        same(flow.coarse(), fresh.coarse());
        same(flow.fine(), fresh.fine());
        for (outlet, gravity) in [(17., [0.; 3]), (0., [0.5, -9.81, 0.25])] {
            let mut forced = inlet_bracket(PressureBackend::Multigrid, outlet, gravity);
            initialize_bracket(&mut forced);
            assert!(speed_difference(flow.coarse(), forced.coarse()) < 1e-11);
            assert!(speed_difference(flow.fine(), forced.fine()) < 1e-11);
        }
        let first = flow.step(DT, |_| false).unwrap();
        assert_eq!((first.fine.generation, first.fine.interval_start), (1, 0.));
        assert!(first.fine.solid_load.is_some());
        channel_budget(&first);
        assert!(matches!(
            flow.initialize_coupled_inlet(|_| false),
            Err(Error::UnsupportedWallRefinement)
        ));
    }

    #[test]
    #[ignore = "requires CUDA hardware and the cuda feature"]
    fn bracket_matches_cuda() {
        let mut cpu = inlet_bracket(PressureBackend::Multigrid, 17., [0.; 3]);
        let mut gpu = inlet_bracket(PressureBackend::CudaMultigrid, 17., [0.; 3]);
        initialize_bracket(&mut cpu);
        initialize_bracket(&mut gpu);
        assert!(speed_difference(cpu.coarse(), gpu.coarse()) < 1e-8);
        assert!(speed_difference(cpu.fine(), gpu.fine()) < 1e-8);
    }
}
