//! Open SST invariants and an independent work calculation for a sheared plug.
use rheon::{
    Axis, GridGeometry, PressureSettings,
    voxel_material::{
        Inflow, MaterialPair, MaterialProperties, NoSlipWalls, OpenBoundaries, OpenFace,
        OpenSstSimulation as Flow, SstBoundaries, SstInflow, SstProduction, VoxelMaterialConfig,
        VoxelMaterialError as Error, VoxelMaterialPhysics, VoxelMaterialSimulation as Simulation,
        VoxelMaterialStage as Stage,
    },
};

const NX: usize = 5;
const NY: usize = 6;
const NZ: usize = 7;
const N: usize = NX * NY * NZ;
const H: [f64; 3] = [0.2, 0.1, 0.08];
const RHO: f64 = 1.4;
const NU: f64 = 0.001;
const DT: f64 = 0.0005;
const LIMIT: usize = 16 << 20;
const GAS: Inflow = Inflow {
    liquid_fraction: 0.,
    temperature_kelvin: 300.,
};
const K: f64 = 0.02;
const W: f64 = 0.4;
const STRAIN: SstProduction = SstProduction::StrainWork;

fn build(phase: f64, wall: bool, limit: usize) -> Simulation {
    let fluid = MaterialProperties::new(RHO, NU * RHO).unwrap();
    let mut open = OpenBoundaries::default();
    open.0[0] = [Some(OpenFace::Pressure {
        pressure_pa: 0.,
        inflow: GAS,
    }); 2];
    Simulation::new_with_physics(
        GridGeometry::new([NX as u64, NY as u64, NZ as u64], H, [0.; 3]).unwrap(),
        MaterialPair::new(fluid, fluid),
        &[phase; N],
        VoxelMaterialConfig {
            pressure: PressureSettings {
                relative_residual: 1e-10,
                absolute_residual: 1e-12,
                divergence_limit: 1e-7,
                max_iterations: 1000,
            },
            memory_limit: limit,
            gravity: [0.; 3],
        },
        VoxelMaterialPhysics {
            periodic_axes: [false, false, true],
            no_slip_walls: NoSlipWalls([[false; 2], [wall; 2], [false; 2]]),
            open_boundaries: open,
            ..Default::default()
        },
    )
    .unwrap()
}

fn reservoirs() -> SstBoundaries {
    let mut bc = SstBoundaries::default();
    bc.0[0] = [Some(SstInflow { k: K, omega: W }); 2];
    bc
}

fn flow() -> Flow {
    Flow::new(
        build(0., true, LIMIT),
        &[K; N],
        &[W; N],
        reservoirs(),
        STRAIN,
    )
    .unwrap()
}

fn profile(y: usize, z: usize) -> f64 {
    0.3 + 0.07 * (y as f64).powi(2) + 0.035 * z as f64
}

fn initialize(flow: &mut Flow) {
    flow.initialize_velocity(|axis, [_, y, z]| if axis == Axis::X { profile(y, z) } else { 0. })
        .unwrap();
}

fn near(a: f64, b: f64) {
    assert!(
        (a - b).abs() < 2e-11 * a.abs().max(b.abs()).max(1e-7),
        "{a} vs {b}"
    );
}

#[test]
fn invalid_boundaries_materials_and_memory_fail_at_setup() {
    let attempt = |sim, b| Flow::new(sim, &[K; N], &[W; N], b, STRAIN);
    for invalid in [
        None,
        Some(SstInflow { k: -1., omega: 1. }),
        Some(SstInflow {
            k: f64::INFINITY,
            omega: 1.,
        }),
        Some(SstInflow { k: 0., omega: 0. }),
        Some(SstInflow {
            k: 1.,
            omega: f64::NAN,
        }),
    ] {
        let mut b = reservoirs();
        b.0[0][1] = invalid;
        assert!(matches!(
            attempt(build(0., true, LIMIT), b),
            Err(Error::InvalidSettings)
        ));
    }
    for axis in [1, 2] {
        let mut b = reservoirs();
        b.0[axis][0] = b.0[0][0];
        assert!(attempt(build(0., true, LIMIT), b).is_err());
    }
    for invalid in [
        build(0.25, true, LIMIT),
        build(1., true, LIMIT),
        build(0., false, LIMIT),
    ] {
        assert!(matches!(
            attempt(invalid, reservoirs()),
            Err(Error::InvalidSettings)
        ));
    }
    let mut late = build(0., true, LIMIT);
    late.step(DT, |_| false).unwrap();
    assert!(attempt(late, reservoirs()).is_err());
    let bytes = flow().allocated_bytes();
    assert!(attempt(build(0., true, bytes - 1), reservoirs()).is_err());
    assert!(attempt(build(0., true, bytes), reservoirs()).is_ok());
}

#[test]
fn rollback_keeps_the_velocity_scalars_and_work_from_the_same_step() {
    let mut sim = flow();
    initialize(&mut sim);
    let initial = sim.state().velocity(Axis::X).to_vec();
    for bad in [Axis::X, Axis::Y] {
        assert!(
            sim.initialize_velocity(|a, p| if a == bad && p == [0, 0, 0] { 1. } else { 0. })
                .is_err()
        );
        assert_eq!(sim.state().velocity(Axis::X), initial);
    }
    assert!(sim.report().is_none());
    sim.enable_pressure_modes().unwrap();
    let accepted = sim.step(0.5, |_| false).unwrap();
    assert!(accepted.attempts > 1 && accepted.dt < 0.5);
    let velocity = sim.state().velocity(Axis::X).to_vec();
    let (k, w) = sim.fields();
    let snapshot = (k.to_vec(), w.to_vec(), sim.report(), sim.eddy_viscosity());
    assert!(sim.enable_pressure_modes().is_err());
    assert!(sim.initialize_velocity(|_, _| 0.).is_err());
    for cancel in [Stage::Viscosity, Stage::Projection, Stage::BeforeCommit] {
        assert!(matches!(
            sim.step(DT, |s| s == cancel),
            Err(Error::Cancelled)
        ));
        assert_eq!(sim.state().velocity(Axis::X), velocity);
        assert_eq!(sim.fields(), (snapshot.0.as_slice(), snapshot.1.as_slice()));
        assert_eq!(sim.report(), snapshot.2);
        assert_eq!(sim.eddy_viscosity(), snapshot.3);
        assert_eq!(sim.last_report().unwrap().time, accepted.time);
    }
    sim.step(DT, |_| false).unwrap();
    assert_eq!(sim.state().generation(), 2);
}

#[test]
fn periodic_seam_and_open_ends_share_mixed_shear_work() {
    // A transverse shear profile independent of x enters and leaves
    // through pressure openings. The momentum predictor is unchanged.
    // Each interior X plane has one XY row per adjacent y pair and one
    // XZ row per adjacent z pair. The two ends have no mixed rows.
    let mut sim = flow();
    initialize(&mut sim);
    let step = sim.step(DT, |_| false).unwrap();
    let r = sim.report().unwrap();
    let mut expected = 0.;
    for y in 0..NY {
        for z in 0..NZ {
            let u = profile(y, z);
            let dz = (profile(y, (z + 1) % NZ) - u) / H[2];
            expected += dz * dz;
            if y + 1 < NY {
                let dy = (profile(y + 1, z) - u) / H[1];
                expected += dy * dy;
            }
        }
    }
    near(
        r.molecular_bulk_work,
        expected * (NX - 1) as f64 * NU * DT / N as f64,
    );
    near(r.bulk_work - r.molecular_bulk_work, r.strain_production);
    assert!(r.k.production > 0. && r.k.production < r.strain_production);
    assert!(r.k.production <= 0.9 * K * W * DT * (1. + 1e-12));
    let mut wall = 0.;
    for y in [0, NY - 1] {
        for z in 0..NZ {
            wall += 2. * NU * profile(y, z).powi(2) / H[1].powi(2);
        }
    }
    let mass = RHO * H.iter().product::<f64>() * N as f64;
    near(
        r.bulk_work + DT * wall / (NY * NZ) as f64,
        step.viscosity.dissipation * DT / mass,
    );
    near(
        step.viscosity.domain_wall_force_n[1][0][0],
        (0..NZ)
            .map(|z| 2. * NU * RHO * profile(0, z) * H[0] * H[2] * NX as f64 / H[1])
            .sum(),
    );
}

#[test]
fn evolving_open_flow_matches_uncapped_work_before_the_limiter() {
    let mut sim = flow();
    sim.enable_pressure_modes().unwrap();
    initialize(&mut sim);
    for _ in 0..24 {
        sim.step(DT, |_| false).unwrap();
        let r = sim.report().unwrap();
        near(r.bulk_work - r.molecular_bulk_work, r.strain_production);
        assert!(r.k.production <= r.strain_production * (1. + 1e-12));
        assert!(sim.fields().0.iter().all(|q| *q >= 0.));
        assert!(sim.fields().1.iter().all(|q| *q > 0.));
    }
}

#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
#[test]
#[ignore = "requires a CUDA device"]
fn gpu_bulk_work_agrees_with_the_host_on_an_open_domain() {
    let (mut cpu, mut gpu) = (flow(), flow());
    gpu.enable_cuda_viscosity(LIMIT).unwrap();
    for sim in [&mut cpu, &mut gpu] {
        sim.enable_pressure_modes().unwrap();
        initialize(sim);
    }
    for _ in 0..8 {
        cpu.step(DT, |_| false).unwrap();
        gpu.step(DT, |_| false).unwrap();
        let r = gpu.report().unwrap();
        near(r.bulk_work - r.molecular_bulk_work, r.strain_production);
        near(r.bulk_work, cpu.report().unwrap().bulk_work);
        near(r.k.production, cpu.report().unwrap().k.production);
        for (a, b) in cpu.fields().0.iter().zip(gpu.fields().0) {
            near(*a, *b);
        }
    }
}
