//! Exercise the inlet trace through physical and staggered momentum transfers.
use rheon::{
    Axis, GridGeometry, PressureSettings,
    voxel_material::{
        Inflow, MaterialPair, MaterialProperties, MomentumTransport, NoSlipWalls, OpenBoundaries,
        OpenFace, OpenSstSimulation as Flow, PressureBackend, SstBoundaries, SstInflow,
        SstProduction, VoxelMaterialConfig, VoxelMaterialError as Error, VoxelMaterialPhysics,
        VoxelMaterialSimulation, VoxelMaterialStage as Stage,
    },
};

const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const N: [usize; 3] = [4, 5, 6];
const CELLS: usize = N[0] * N[1] * N[2];
const H: [f64; 3] = [0.17, 0.14, 0.09];
const DT: f64 = 0.001;
const RHO: f64 = 1.8;
const MU: f64 = 0.001;
const LIMIT: usize = 16 << 20;
const RESERVOIR: SstInflow = SstInflow { k: 0.03, omega: 3. };

fn build(d: usize, high: bool, scheme: MomentumTransport, limit: usize, ramp: bool) -> Flow {
    with_backend(d, high, scheme, limit, ramp, PressureBackend::Cpu)
}

fn with_backend(
    d: usize,
    high: bool,
    scheme: MomentumTransport,
    limit: usize,
    ramp: bool,
    backend: PressureBackend,
) -> Flow {
    let fluid = MaterialProperties::new(RHO, MU).unwrap();
    let inflow = Inflow {
        liquid_fraction: 0.,
        temperature_kelvin: 300.,
    };
    let mut open = OpenBoundaries::default();
    open.0[d][usize::from(high)] = Some(OpenFace::VelocityInlet {
        speed_m_s: 0.9,
        inflow,
    });
    open.0[d][usize::from(!high)] = Some(OpenFace::Pressure {
        pressure_pa: 0.,
        inflow,
    });
    let mut walls = NoSlipWalls::default();
    walls.0[(d + 1) % 3] = [true; 2];
    let mut periodic = [false; 3];
    periodic[(d + 2) % 3] = true;
    let mut sim = VoxelMaterialSimulation::new_with_pressure_backend(
        GridGeometry::new(N.map(|n| n as u64), H, [0.; 3]).unwrap(),
        MaterialPair::new(fluid, fluid),
        &[0.; CELLS],
        VoxelMaterialConfig {
            pressure: PressureSettings {
                relative_residual: 1e-11,
                absolute_residual: 1e-12,
                divergence_limit: 1e-8,
                max_iterations: 2000,
            },
            memory_limit: limit,
            gravity: [0.; 3],
        },
        VoxelMaterialPhysics {
            open_boundaries: open,
            no_slip_walls: walls,
            periodic_axes: periodic,
            momentum_transport: scheme,
            ..Default::default()
        },
        backend,
    )
    .unwrap();
    if ramp {
        sim.enable_inlet_ramp(0.1).unwrap();
    }
    let mut reservoirs = SstBoundaries::default();
    reservoirs.0[d] = [Some(RESERVOIR); 2];
    Flow::new(
        sim,
        &[0.01; CELLS],
        &[1.; CELLS],
        reservoirs,
        SstProduction::StrainWork,
    )
    .unwrap()
}

fn near(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 2e-13,
        "{actual:e} vs {expected:e}"
    );
}

fn check_flux(d: usize, high: bool, scheme: MomentumTransport) {
    let a = (d + 1) % 3;
    let b = (d + 2) % 3;
    let side = usize::from(high);
    let sign = if high { -1. } else { 1. };
    // One stagnant tile. The interior initially has no transverse velocity.
    let u = |j: usize, k: usize| sign * (0.12 * j as f64 + 0.05 * k as f64);
    let v = |j: usize, k: usize| 0.02 * (j * (N[a] - j)) as f64 * (1. + k as f64);
    let w = |j: usize, k: usize| -0.015 * (1 + j + 2 * k) as f64;
    let mut flow = build(d, high, scheme, LIMIT, false);
    flow.initialize_profiled_inlet(
        AXES[d],
        high,
        |axis, p| if axis == AXES[d] { u(p[a], p[b]) } else { 0. },
        |axis, p| {
            assert_eq!(p[d], side * N[d]);
            assert!(p[b] < N[b]);
            if axis == AXES[a] {
                v(p[a], p[b])
            } else {
                assert_eq!(axis, AXES[b]);
                w(p[a], p[b])
            }
        },
    )
    .unwrap();
    if scheme == MomentumTransport::Centered {
        flow.enable_pressure_modes().unwrap();
    }

    // Integrate mass times each velocity component over the physical
    // inlet tiles. The last periodic tile shares a sample with the first.
    let mut volume = 0.;
    let mut impulse = [0.; 3];
    let mut constrained = 0.;
    for j in 0..N[a] {
        for k in 0..N[b] {
            let swept = DT * H[a] * H[b] * u(j, k).abs();
            volume += swept;
            impulse[d] += RHO * swept * u(j, k);
            impulse[a] += RHO * swept * 0.5 * (v(j, k) + v(j + 1, k));
            impulse[b] += RHO * swept * 0.5 * (w(j, k) + w(j, (k + 1) % N[b]));
            if j == 0 || j + 1 == N[a] {
                constrained -= DT * MU * H[d] * H[b] / H[a] * u(j, k);
            }
        }
    }
    for step in 0..3 {
        let (r, audit) = flow.step_with_open_momentum(DT, |_| false).unwrap();
        assert_eq!(r.dt, DT);
        assert_eq!(flow.state().profiled_inlet(), Some((AXES[d], high)));
        assert!(flow.eddy_viscosity().unwrap().mean_m2_s > 0.);
        let inlet = r.transport.open_exchange[d][side];
        near(inlet.volume_in_m3[1], volume);
        assert_eq!(inlet.volume_out_m3, [0.; 2]);
        near(audit.constrained_shear_ns[d], constrained);
        if step == 0 {
            let fraction = volume / (CELLS as f64 * H.iter().product::<f64>());
            let report = flow.report().unwrap();
            near(report.k.inflow, RESERVOIR.k * fraction);
            near(report.omega.inflow, RESERVOIR.omega * fraction);
            if scheme == MomentumTransport::DonorCell {
                // The first transverse row receives a single upwind
                // transfer from the inlet. Its normal wall reaction must
                // include the eddy viscosity as well as molecular stress.
                let mut molecular = 0.;
                for k in 0..N[b] {
                    let speed = 0.5 * (u(0, k) + u(1, k)).abs();
                    let velocity = DT * speed / H[d] * v(1, k);
                    molecular -= 2. * MU * DT * H[d] * H[b] * velocity / H[a];
                }
                assert!(audit.viscosity_ns[a][0] < molecular - 2e-13);
            }
        }
        for (c, expected) in impulse.into_iter().enumerate() {
            near(inlet.momentum_in_kg_m_s[c], expected);
            near(audit.closure_ns[c], 0.);
            if step == 0 {
                // The initial outlet transports exactly the normal
                // momentum entering the box and no transverse momentum.
                let net = if c == d { 0. } else { expected };
                near(audit.transport_ns[c], net);
                near(audit.dual_exterior_ns[c], net);
            }
        }
        for j in 0..N[a] {
            for k in 0..N[b] {
                let mut p = [0; 3];
                p[d] = side * N[d];
                p[a] = j;
                p[b] = k;
                let i = flow.state().geometry().face_index(AXES[d], p).unwrap();
                assert_eq!(flow.state().velocity(AXES[d])[i], u(j, k));
            }
        }
    }
}

#[test]
fn mirrored_profiles_hold_their_velocity_and_transfer_all_three_momenta() {
    for d in 0..3 {
        for high in [false, true] {
            for scheme in [
                MomentumTransport::DonorCell,
                MomentumTransport::LimitedLinear,
                MomentumTransport::Centered,
            ] {
                check_flux(d, high, scheme);
            }
        }
    }
}

fn initialize(flow: &mut Flow) -> Result<(), Error> {
    flow.initialize_profiled_inlet(
        Axis::X,
        false,
        |axis, p| {
            if axis == Axis::X {
                0.1 * p[1] as f64
            } else {
                0.
            }
        },
        |axis, _| if axis == Axis::Z { -0.12 } else { 0. },
    )
}

#[test]
fn profile_setup_checks_budget_and_rejects_replacement_and_ramps() {
    let fresh = |limit, ramp| build(0, false, MomentumTransport::Centered, limit, ramp);
    let mut flow = fresh(LIMIT, false);
    let original = flow.allocated_bytes();
    initialize(&mut flow).unwrap();
    let required = flow.allocated_bytes();
    assert!(required > original);
    let mut short = fresh(required - 1, false);
    assert_eq!(
        initialize(&mut short),
        Err(Error::BufferLimit {
            required,
            limit: required - 1
        })
    );
    assert_eq!(short.allocated_bytes(), original);
    assert_eq!(short.state().profiled_inlet(), None);
    initialize(&mut fresh(required, false)).unwrap();
    assert_eq!(
        initialize(&mut fresh(LIMIT, true)),
        Err(Error::InvalidSettings)
    );
    assert_eq!(initialize(&mut flow), Err(Error::InvalidSettings));
    assert_eq!(
        flow.initialize_velocity(|axis, _| if axis == Axis::X { 0.9 } else { 0. }),
        Err(Error::InvalidSettings)
    );
    let mut late = fresh(LIMIT, false);
    late.step(DT, |_| false).unwrap();
    assert_eq!(initialize(&mut late), Err(Error::InvalidSettings));
}

#[test]
fn invalid_profiles_do_not_publish_a_partial_field() {
    let mut flow = build(0, false, MomentumTransport::Centered, LIMIT, false);
    let initial = AXES.map(|axis| flow.state().velocity(axis).to_vec());
    let bytes = flow.allocated_bytes();
    let normal = |axis, _| if axis == Axis::X { 0.3 } else { 0. };
    let zero = |_, _| 0.;
    assert_eq!(
        flow.initialize_profiled_inlet(Axis::X, true, normal, zero),
        Err(Error::InvalidSettings)
    );
    assert_eq!(
        flow.initialize_profiled_inlet(Axis::X, false, zero, zero),
        Err(Error::InvalidSettings)
    );
    assert_eq!(
        flow.initialize_profiled_inlet(Axis::X, false, |a, p| -normal(a, p), zero),
        Err(Error::InvalidSettings)
    );
    assert_eq!(
        flow.initialize_profiled_inlet(Axis::X, false, normal, |a, p| {
            if a == Axis::Y && p[1] == N[1] { 1. } else { 0. }
        }),
        Err(Error::InvalidSettings)
    );
    assert_eq!(
        flow.initialize_profiled_inlet(Axis::X, false, normal, |_, _| f64::NAN),
        Err(Error::ArithmeticFailure)
    );
    assert!(matches!(
        flow.initialize_profiled_inlet(
            Axis::X,
            false,
            |a, p| normal(a, p) * (1 + p[0]) as f64,
            zero
        ),
        Err(Error::Divergence { .. })
    ));
    assert_eq!(flow.state().profiled_inlet(), None);
    assert_eq!(flow.allocated_bytes(), bytes);
    for (axis, u) in AXES.into_iter().zip(initial) {
        assert_eq!(flow.state().velocity(axis), u);
    }
    initialize(&mut flow).unwrap();
}

#[test]
fn cancelled_audit_keeps_all_accepted_fields_and_the_inlet_for_retry() {
    let advance = || {
        let mut flow = build(0, false, MomentumTransport::Centered, LIMIT, false);
        initialize(&mut flow).unwrap();
        flow.step(DT, |_| false).unwrap();
        flow
    };
    let mut flow = advance();
    let mut control = advance();
    assert!(matches!(
        flow.step_with_open_momentum(DT, |s| s == Stage::BeforeCommit),
        Err(Error::Cancelled)
    ));
    assert_eq!(flow.state().generation(), 1);
    assert_eq!(flow.state().profiled_inlet(), Some((Axis::X, false)));
    assert_eq!(flow.state().pressure(), control.state().pressure());
    assert_eq!(flow.fields(), control.fields());
    assert_eq!(flow.report(), control.report());
    for axis in AXES {
        assert_eq!(flow.state().velocity(axis), control.state().velocity(axis));
    }
    let (_, retry) = flow.step_with_open_momentum(DT, |_| false).unwrap();
    let (_, expected) = control.step_with_open_momentum(DT, |_| false).unwrap();
    assert_eq!(retry, expected);
}

#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
#[test]
#[ignore = "requires a CUDA device"]
fn profiled_opening_agrees_on_cpu_and_cuda_multigrid() {
    let make = |backend| {
        let mut flow = with_backend(0, false, MomentumTransport::Centered, LIMIT, false, backend);
        initialize(&mut flow).unwrap();
        flow
    };
    let mut cpu = make(PressureBackend::Multigrid);
    let mut gpu = make(PressureBackend::CudaMultigrid);
    gpu.enable_cuda_viscosity(LIMIT).unwrap();
    for _ in 0..5 {
        let (_, a) = cpu.step_with_open_momentum(DT, |_| false).unwrap();
        let (_, b) = gpu.step_with_open_momentum(DT, |_| false).unwrap();
        for (d, axis) in AXES.into_iter().enumerate() {
            near(b.closure_ns[d], 0.);
            near(a.transport_ns[d], b.transport_ns[d]);
            near(a.constrained_shear_ns[d], b.constrained_shear_ns[d]);
            for (u, v) in cpu
                .state()
                .velocity(axis)
                .iter()
                .zip(gpu.state().velocity(axis))
            {
                assert!((u - v).abs() < 1e-10);
            }
        }
        for (k, l) in cpu.fields().0.iter().zip(gpu.fields().0) {
            near(*k, *l);
        }
    }
}
