//! Public solver contracts for evolving wall-normal velocity profiles.
use rheon::{
    Axis, CollisionMesh, CutCellGeometry, GridGeometry, MeshPolicy, PressureSettings,
    voxel_material::{
        CutWallLoad, Inflow, MaterialPair, MaterialProperties, MomentumTransport, OpenBoundaries,
        OpenFace, OpenMomentum, PressureBackend, VoxelMaterialConfig, VoxelMaterialError as Error,
        VoxelMaterialPhysics as Physics, VoxelMaterialSimulation as Simulation,
        VoxelMaterialStage as Stage, VoxelMaterialStepReport as Step,
    },
};

#[path = "voxel_wall_strip_contract/applied.rs"]
mod applied;
#[path = "voxel_wall_strip_contract/depth.rs"]
mod depth;
#[path = "voxel_wall_strip_contract/edge.rs"]
mod edge;
#[path = "voxel_wall_strip_contract/forcing.rs"]
mod forcing;
#[path = "voxel_wall_strip_contract/graded.rs"]
mod graded;
#[path = "voxel_wall_strip_contract/guards.rs"]
mod guards;
#[path = "voxel_wall_strip_contract/loads.rs"]
mod loads;
#[path = "voxel_wall_strip_contract/minimum.rs"]
mod minimum;
#[path = "voxel_wall_strip_contract/regions.rs"]
mod regions;
#[path = "voxel_wall_strip_contract/response.rs"]
mod response;
#[path = "voxel_wall_strip_contract/selection.rs"]
mod selection;
#[path = "voxel_wall_strip_contract/tapered.rs"]
mod tapered;

const LIMIT: usize = 64 << 20;
const SPLIT: usize = 8;
const DT: f64 = 0.002;
const RHO: f64 = 2.;
const MU: f64 = 0.02;
const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const H: Vector = [0.0625, 0.078125, 0.09375];
const LOW: Vector = [4.5, 4.25, 4.625];
const HIGH: Vector = [10.625, 11.5, 11.25];
type Vector = [f64; 3];

fn prism(lo: Vector, hi: Vector) -> CutCellGeometry {
    let grid = GridGeometry::new([16; 3], H, [0.; 3]).unwrap();
    let vertices = (0..8)
        .map(|i| std::array::from_fn(|d| H[d] * if i & (1 << d) == 0 { lo[d] } else { hi[d] }))
        .collect();
    let mesh = CollisionMesh::new(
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
    .unwrap();
    CutCellGeometry::from_convex_mesh(&grid, &mesh, LIMIT).unwrap()
}

fn config(memory_limit: usize) -> VoxelMaterialConfig {
    VoxelMaterialConfig {
        gravity: [0.; 3],
        pressure: PressureSettings {
            relative_residual: 1e-11,
            absolute_residual: 1e-12,
            divergence_limit: 1e-8,
            max_iterations: 2000,
        },
        memory_limit,
    }
}

fn openings(ramp: bool, liquid_fraction: f64) -> OpenBoundaries {
    let inflow = Inflow {
        temperature_kelvin: 300.,
        liquid_fraction,
    };
    let inlet = if ramp {
        OpenFace::VelocityInlet {
            speed_m_s: 0.1,
            inflow,
        }
    } else {
        OpenFace::Pressure {
            pressure_pa: 1.,
            inflow,
        }
    };
    let mut open = OpenBoundaries::default();
    open.0[0] = [
        Some(inlet),
        Some(OpenFace::Pressure {
            pressure_pa: 0.,
            inflow,
        }),
    ];
    open
}

fn model(
    cut: &CutCellGeometry,
    backend: PressureBackend,
    limit: usize,
    mu: f64,
    phase: f64,
    open_boundaries: OpenBoundaries,
) -> Simulation {
    let grid = cut.geometry();
    let fluid = MaterialProperties::new(RHO, mu).unwrap();
    Simulation::new_with_cut_cells(
        grid.clone(),
        MaterialPair::new(fluid, fluid),
        &vec![phase; grid.cell_len()],
        config(limit),
        Physics {
            open_boundaries,
            momentum_transport: MomentumTransport::Centered,
            ..Default::default()
        },
        backend,
        cut,
    )
    .unwrap()
}

fn ramped(cut: &CutCellGeometry, backend: PressureBackend) -> Simulation {
    let mut s = model(cut, backend, LIMIT, MU, 1., openings(true, 1.));
    s.enable_integrated_inlet_ramp(2.5 * DT).unwrap();
    s.enable_wall_strips(SPLIT).unwrap();
    if backend.is_cuda() {
        s.enable_cuda_bulk(LIMIT).unwrap();
    }
    s
}

fn endpoint(s: &Simulation) -> Vec<Vector> {
    s.state()
        .cut_wall_shear_pa()
        .map(|r| r.unwrap().1)
        .collect()
}

fn same_state(a: &Simulation, b: &Simulation) {
    assert_eq!(
        a.last_report().map(|r| r.solid_load),
        b.last_report().map(|r| r.solid_load)
    );
    // Equal parent velocities alone cannot detect a leaked sublayer update.
    assert_eq!(endpoint(a), endpoint(b));
    let (a, b) = (a.state(), b.state());
    assert_eq!(a.generation(), b.generation());
    assert_eq!(a.time(), b.time());
    assert_eq!(a.open_boundaries(), b.open_boundaries());
    assert_eq!(a.liquid_fraction(), b.liquid_fraction());
    assert_eq!(a.pressure(), b.pressure());
    for axis in AXES {
        assert_eq!(a.velocity(axis), b.velocity(axis));
    }
}

#[test]
fn cancelled_trial_preserves_profiles_and_replays_the_clean_interval() {
    let cut = prism(LOW, HIGH);
    let mut flow = ramped(&cut, PressureBackend::Multigrid);
    let mut clean = ramped(&cut, PressureBackend::Multigrid);
    let bytes = flow.allocated_bytes();
    for generation in 1..=3 {
        assert!(matches!(
            flow.step_with_open_wall_loads(DT, |s| s == Stage::BeforeCommit),
            Err(Error::Cancelled)
        ));
        same_state(&flow, &clean);
        let (step, audit, loads) = flow.step_with_open_wall_loads(DT, |_| false).unwrap();
        let (control, expected, patches) = clean.step_with_open_wall_loads(DT, |_| false).unwrap();
        assert_eq!(step.generation, generation);
        assert!(step.viscosity.implicit_damping_j > 0.);
        assert_eq!(control.solid_load, step.solid_load);
        assert_eq!(audit, expected);
        assert_eq!(loads, patches);
        same_state(&flow, &clean);
        assert_eq!(flow.allocated_bytes(), bytes);
        loads::check(&flow, step, audit, &loads);
    }
}

#[test]
fn shortened_retry_matches_a_direct_step_and_ordinary_continuation() {
    let cut = prism(LOW, HIGH);
    let mut flow = ramped(&cut, PressureBackend::Multigrid);
    let mut clean = ramped(&cut, PressureBackend::Multigrid);
    let (step, audit, loads) = flow.step_with_open_wall_loads(1., |_| false).unwrap();
    assert!(step.attempts > 1 && step.dt < 1.);
    let (direct, expected, patches) = clean.step_with_open_wall_loads(step.dt, |_| false).unwrap();
    assert_eq!(direct.attempts, 1);
    assert_eq!(loads, patches);
    assert_eq!(audit, expected);
    same_state(&flow, &clean);
    loads::check(&flow, step, audit, &loads);
    let ordinary = flow.step(DT, |_| false).unwrap();
    let (captured, _, _) = clean.step_with_open_wall_loads(DT, |_| false).unwrap();
    assert_eq!(ordinary.solid_load, captured.solid_load);
    same_state(&flow, &clean);
}

#[test]
#[ignore = "requires the cuda feature and a CUDA device"]
fn cuda_bulk_preserves_cancelled_profiles_and_matches_cpu_on_all_components() {
    let cut = prism(LOW, HIGH);
    let mut cpu = ramped(&cut, PressureBackend::Multigrid);
    let mut gpu = ramped(&cut, PressureBackend::CudaMultigrid);
    let mut largest = [0_f64; 3];
    for _ in 0..3 {
        let before = endpoint(&gpu);
        let pressure = gpu.state().pressure().map(<[f64]>::to_vec);
        let velocities = AXES.map(|a| gpu.state().velocity(a).to_vec());
        assert!(matches!(
            gpu.step_with_open_wall_loads(DT, |s| s == Stage::BeforeCommit),
            Err(Error::Cancelled)
        ));
        assert_eq!(before, endpoint(&gpu));
        assert_eq!(pressure.as_deref(), gpu.state().pressure());
        assert_eq!(velocities, AXES.map(|a| gpu.state().velocity(a).to_vec()));
        let (_, _, expected) = cpu.step_with_open_wall_loads(DT, |_| false).unwrap();
        let (step, audit, actual) = gpu.step_with_open_wall_loads(DT, |_| false).unwrap();
        loads::check(&gpu, step, audit, &actual);
        assert_eq!(actual.len(), expected.len());
        for axis in AXES {
            for (a, b) in cpu
                .state()
                .velocity(axis)
                .iter()
                .zip(gpu.state().velocity(axis))
            {
                largest[0] = largest[0].max((a - b).abs());
            }
        }
        for (a, b) in expected.iter().zip(actual) {
            largest[1] = largest[1].max((a.pressure_pa - b.pressure_pa).abs());
            for d in 0..3 {
                largest[2] = largest[2].max((a.shear_pa[d] - b.shear_pa[d]).abs());
            }
        }
    }
    eprintln!("CPU/CUDA maximum velocity, pressure and shear differences {largest:?}");
    assert!(largest.into_iter().all(|v| v < 1e-9));
}
