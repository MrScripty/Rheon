//! Shear on fully developed X sections of a channel with a nonuniform
//! turbulent viscosity. Compare the first interval before the ends evolve.
use rheon::{
    Axis, GridGeometry, PressureSettings,
    voxel_material::{
        BackwardStep, ChannelSstBalance, ForcedCutSimulation, Inflow, MaterialPair,
        MaterialProperties, MomentumTransport, NoSlipWalls, OpenBoundaries, OpenFace,
        OpenSstSimulation, PressureBackend, SstBoundaries, SstInflow, SstProduction,
        VoxelMaterialConfig, VoxelMaterialError as Error, VoxelMaterialPhysics,
        VoxelMaterialSimulation, VoxelMaterialStage as Stage,
        sst_column::{SstColumn, SstLayer},
    },
};

const NX: usize = 7;
const NY: usize = 6;
const NZ: usize = 4;
const N: usize = NX * NY * NZ;
const DX: f64 = 0.1875;
const DY: f64 = 0.125;
const DZ: f64 = 0.0625;
const DT: f64 = 0.0005;
const RHO: f64 = 1.6;
const NU: f64 = 0.0004;
const LIMIT: usize = 16 << 20;
const OUTLET: SstInflow = SstInflow {
    k: 0.001,
    omega: 2.,
};
const TRANSPORT: MomentumTransport = MomentumTransport::DonorCell;
const PRODUCTION: SstProduction = SstProduction::StrainWork;

fn profile() -> [SstLayer; NY] {
    std::array::from_fn(|j| SstLayer {
        u: [0.2, 0.78, 1.15, 1.17, 0.79, 0.13][j],
        k: [0.003, 0.011, 0.04, 0.08, 0.014, 0.009][j],
        omega: [8., 4., 2., 1., 3., 15.][j],
    })
}

fn fluid() -> MaterialProperties {
    MaterialProperties::new(RHO, RHO * NU).unwrap()
}

fn grid() -> GridGeometry {
    GridGeometry::new([NX as u64, NY as u64, NZ as u64], [DX, DY, DZ], [0.; 3]).unwrap()
}

fn config() -> VoxelMaterialConfig {
    VoxelMaterialConfig {
        gravity: [0.; 3],
        pressure: PressureSettings {
            relative_residual: 1e-10,
            absolute_residual: 1e-12,
            divergence_limit: 1e-8,
            max_iterations: 2000,
        },
        memory_limit: LIMIT,
    }
}

fn open(rows: &[SstLayer; NY]) -> OpenSstSimulation {
    let faces: [f64; NY + 1] = std::array::from_fn(|i| i as f64 * DY);
    let column = SstColumn::new(&faces, rows, fluid(), PRODUCTION, LIMIT).unwrap();
    OpenSstSimulation::new_with_channel_inlet(
        grid(),
        config(),
        &column,
        0.,
        OUTLET,
        TRANSPORT,
        PressureBackend::Cpu,
    )
    .unwrap()
}

fn periodic(rows: &[SstLayer; NY]) -> ForcedCutSimulation {
    let sim = VoxelMaterialSimulation::new_with_physics(
        grid(),
        MaterialPair::new(fluid(), fluid()),
        &[0.; N],
        config(),
        VoxelMaterialPhysics {
            periodic_axes: [true, false, true],
            no_slip_walls: NoSlipWalls([[false; 2], [true; 2], [false; 2]]),
            momentum_transport: TRANSPORT,
            ..Default::default()
        },
    )
    .unwrap();
    let mut flow = ForcedCutSimulation::new_channel(sim).unwrap();
    flow.initialize_channel_velocity(|a, p| if a == Axis::X { rows[p[1]].u } else { 0. })
        .unwrap();
    let k: [f64; N] = std::array::from_fn(|i| rows[i / NX % NY].k);
    let omega: [f64; N] = std::array::from_fn(|i| rows[i / NX % NY].omega);
    flow.enable_channel_sst_with_production(&k, &omega, PRODUCTION)
        .unwrap();
    flow
}

fn near(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() <= 2e-12 * expected.abs().max(1e-5),
        "{actual:e} vs {expected:e}"
    );
}

type Section = [[SstLayer; NY]; NZ];

// For a parallel profile, |S| is the magnitude of the transverse gradient.
// Reflect U oddly across the no-slip walls for the cell-centred limiter.
fn dynamic_viscosity(section: &Section, z: usize, j: usize) -> f64 {
    let rows = &section[z];
    let SstLayer { u, k, omega } = rows[j];
    let lower = if j == 0 { -u } else { rows[j - 1].u };
    let upper = if j + 1 == NY { -u } else { rows[j + 1].u };
    let uy = (upper - lower) / (2. * DY);
    let uz = (section[(z + 1) % NZ][j].u - section[(z + NZ - 1) % NZ][j].u) / (2. * DZ);
    let strain = uy.hypot(uz);
    let d = (j.min(NY - 1 - j) as f64 + 0.5) * DY;
    let a = 2. * k.sqrt() / (0.09 * omega * d);
    let b = 500. * NU / (omega * d * d);
    let f2 = a.max(b).powi(2).tanh();
    RHO * (NU + 0.31 * k / (0.31 * omega).max(strain * f2))
}

fn check_first_interval(mut flow: OpenSstSimulation, section: &Section) -> [f64; 2] {
    let (step, audit) = flow.step_with_open_momentum(DT, |_| false).unwrap();
    assert_eq!(step.dt, DT);
    let mut impulse = [0.; 2];
    let mut work = 0.;
    let mut molecular = 0.;
    for z in 0..NZ {
        for j in 0..NY {
            let mu = dynamic_viscosity(section, z, j);
            let mut edge = |other_z: usize, other_j: usize, spacing, component: usize| {
                let neighbor = dynamic_viscosity(section, other_z, other_j);
                let harmonic = 2. / (1. / mu + 1. / neighbor);
                let gradient: f64 = (section[other_z][other_j].u - section[z][j].u) / spacing;
                impulse[component] += harmonic * gradient * DY * DZ * DT;
                work += harmonic * gradient.powi(2) * DT / (RHO * (NY * NZ) as f64);
                molecular += NU * gradient.powi(2) * DT / (NY * NZ) as f64;
            };
            if j + 1 < NY {
                edge(z, j + 1, DY, 0);
            }
            edge((z + 1) % NZ, j, DZ, 1);
        }
    }
    for ([x, y, z], sign) in audit.channel_end_shear_ns.into_iter().zip([-1., 1.]) {
        near(x, 0.);
        near(y, sign * impulse[0]);
        near(z, sign * impulse[1]);
    }
    assert!(audit.closure_ns.iter().all(|x| x.abs() < 1e-11));
    let report = flow.report().unwrap();
    near(report.bulk_work, work);
    near(report.molecular_bulk_work, molecular);
    near(report.strain_production, work - molecular);
    impulse
}

#[test]
fn developed_sections_supply_opposite_harmonic_shear_impulses() {
    let mut rows = profile();
    for _ in 0..2 {
        let mut flow = open(&rows);
        flow.enable_developed_end_shear().unwrap();
        let [y, z] = check_first_interval(flow, &[rows; NZ]);
        assert!(y.abs() > 1e-9);
        assert_eq!(z, 0.);
        rows.reverse();
    }
}

#[test]
fn spanwise_varying_inlet_includes_each_periodic_seam_edge_once() {
    let section: Section = std::array::from_fn(|z| {
        profile().map(|q| SstLayer {
            u: q.u * [0.63, 1.23, 0.90, 1.42][z],
            k: q.k * [0.26, 0.42, 1.77, 0.86][z],
            ..q
        })
    });
    let inflow = Inflow {
        liquid_fraction: 0.,
        temperature_kelvin: 300.,
    };
    let mut open = OpenBoundaries::default();
    open.0[0] = [
        Some(OpenFace::VelocityInlet {
            speed_m_s: 1.,
            inflow,
        }),
        Some(OpenFace::Pressure {
            pressure_pa: 0.,
            inflow,
        }),
    ];
    let sim = VoxelMaterialSimulation::new_with_physics(
        grid(),
        MaterialPair::new(fluid(), fluid()),
        &[0.; N],
        config(),
        VoxelMaterialPhysics {
            periodic_axes: [false, false, true],
            no_slip_walls: NoSlipWalls([[false; 2], [true; 2], [false; 2]]),
            open_boundaries: open,
            momentum_transport: TRANSPORT,
            ..Default::default()
        },
    )
    .unwrap();
    let mut reservoirs = SstBoundaries::default();
    reservoirs.0[0] = [Some(OUTLET); 2];
    let cells: [SstLayer; N] = std::array::from_fn(|i| section[i / (NX * NY)][i / NX % NY]);
    let mut flow = OpenSstSimulation::new(
        sim,
        &cells.map(|q| q.k),
        &cells.map(|q| q.omega),
        reservoirs,
        PRODUCTION,
    )
    .unwrap();
    flow.enable_developed_end_shear().unwrap();
    flow.initialize_profiled_inlet(
        Axis::X,
        false,
        |axis, [_, j, z]| if axis == Axis::X { section[z][j].u } else { 0. },
        |_, _| 0.,
    )
    .unwrap();
    flow.set_inflow_profile(Axis::X, false, |[_, j, z]| {
        let q = section[z][j];
        SstInflow {
            k: q.k,
            omega: q.omega,
        }
    })
    .unwrap();
    assert!(matches!(
        flow.step_with_open_momentum(DT, |s| s == Stage::BeforeCommit),
        Err(Error::Cancelled)
    ));
    let [y, z] = check_first_interval(flow, &section);
    assert!(y.abs() > 1e-9 && z.abs() > 1e-9);
}

fn same_budget(open: ChannelSstBalance, periodic: ChannelSstBalance, expected_inflow: f64) {
    near(open.inflow, expected_inflow);
    near(open.outflow, expected_inflow);
    assert_eq!((periodic.inflow, periodic.outflow), (0., 0.));
    near(open.before, periodic.before);
    near(open.after, periodic.after);
    near(open.production, periodic.production);
    near(open.destruction, periodic.destruction);
    near(open.cross_diffusion, periodic.cross_diffusion);
    near(open.wall, periodic.wall);
    assert!(open.defect < 1e-13 && periodic.defect < 1e-13);
}

#[test]
fn the_two_half_sections_complete_the_periodic_work_and_scalar_budgets() {
    let rows = profile();
    let mut duct = open(&rows);
    let mut channel = periodic(&rows);
    duct.enable_developed_end_shear().unwrap();
    let a = duct.step(DT, |_| false).unwrap();
    let b = channel.step_channel(DT, |_| false).unwrap();
    assert_eq!((a.dt, b.dt), (DT, DT));
    near(a.viscosity.dissipation, b.viscosity.dissipation);
    let x = duct.report().unwrap();
    let y = channel.channel_sst_report().unwrap();
    near(x.bulk_work, y.bulk_work);
    near(x.molecular_bulk_work, y.molecular_bulk_work);
    near(x.strain_production, y.strain_production);
    let rate = DT / (NX as f64 * DX * NY as f64);
    same_budget(x.k, y.k, rate * rows.iter().map(|q| q.u * q.k).sum::<f64>());
    same_budget(
        x.omega,
        y.omega,
        rate * rows.iter().map(|q| q.u * q.omega).sum::<f64>(),
    );
    let (k, omega) = duct.fields();
    let (pk, pw) = channel.channel_sst().unwrap();
    for i in 0..N {
        near(k[i], pk[i]);
        near(omega[i], pw[i]);
    }
}

#[test]
fn cancelled_trial_does_not_publish_loads_or_consume_the_selected_boundary() {
    let mut retried = open(&profile());
    let mut fresh = open(&profile());
    retried.enable_developed_end_shear().unwrap();
    fresh.enable_developed_end_shear().unwrap();
    assert!(matches!(
        retried.step_with_open_momentum(DT, |s| s == Stage::BeforeCommit),
        Err(Error::Cancelled)
    ));
    assert_eq!(retried.state().generation(), 0);
    assert!(retried.last_report().is_none() && retried.report().is_none());
    assert_eq!(retried.fields(), fresh.fields());
    for axis in [Axis::X, Axis::Y, Axis::Z] {
        assert_eq!(retried.state().velocity(axis), fresh.state().velocity(axis));
    }
    let (_, retry) = retried.step_with_open_momentum(DT, |_| false).unwrap();
    let (_, control) = fresh.step_with_open_momentum(DT, |_| false).unwrap();
    assert_eq!(retry, control);
    assert_eq!(retried.report(), fresh.report());
}

#[test]
fn default_is_traction_free_and_cannot_be_changed_after_stepping() {
    let mut flow = open(&profile());
    let (_, audit) = flow.step_with_open_momentum(DT, |_| false).unwrap();
    assert_eq!(audit.channel_end_shear_ns, [[0.; 3]; 2]);
    assert_eq!(
        flow.enable_developed_end_shear(),
        Err(Error::UnsupportedDevelopedEnds)
    );
}

#[test]
fn rejects_a_channel_with_a_backward_step() {
    let mut stepped = OpenSstSimulation::new_with_backward_step(
        grid(),
        config(),
        BackwardStep {
            lip: 2,
            height: 2,
            fluid: fluid(),
            inlet_speed_m_s: 1.,
            outlet_pressure_pa: 0.,
            inlet: OUTLET,
            outlet: OUTLET,
            momentum: TRANSPORT,
            pressure_backend: PressureBackend::Cpu,
        },
        &[OUTLET.k; N],
        &[OUTLET.omega; N],
    )
    .unwrap();
    stepped
        .initialize_profiled_inlet(
            Axis::X,
            false,
            |axis, p| if axis == Axis::X && p[1] >= 2 { 1. } else { 0. },
            |_, _| 0.,
        )
        .unwrap();
    assert_eq!(
        stepped.enable_developed_end_shear(),
        Err(Error::UnsupportedDevelopedEnds)
    );
}
