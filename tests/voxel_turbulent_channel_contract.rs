//! Channel acceptance, pressure-gradient response and LES on the real stepper.
use rheon::{
    Axis, GridGeometry, PressureSettings,
    voxel_material::{
        ForcedCutSimulation as Channel, MaterialPair, MaterialProperties, MomentumTransport,
        NoSlipWalls, PressureBackend as Backend, VoxelMaterialConfig, VoxelMaterialError as Error,
        VoxelMaterialPhysics, VoxelMaterialSimulation as Simulation, VoxelMaterialStage as Stage,
    },
};

const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const N: usize = 8;
const MEMORY: usize = 1 << 26;
const DT: f64 = 0.002;

fn make(backend: Backend, rho: f64, normal: usize, limit: usize) -> Simulation {
    simulation(backend, rho, normal, limit, 1.)
}

fn simulation(backend: Backend, rho: f64, normal: usize, limit: usize, drive: f64) -> Simulation {
    let props = MaterialProperties::new(rho, rho * 0.1).unwrap();
    with_properties(backend, props, normal, limit, drive)
}

fn with_properties(
    backend: Backend,
    props: MaterialProperties,
    normal: usize,
    limit: usize,
    drive: f64,
) -> Simulation {
    let mut walls = NoSlipWalls::default();
    walls.0[normal] = [true; 2];
    let mut periodic_axes = [true; 3];
    periodic_axes[normal] = false;
    let mut gravity = [0.; 3];
    gravity[(normal + 2) % 3] = drive;
    Simulation::new_with_pressure_backend(
        GridGeometry::new([N as u64; 3], [2. / N as f64; 3], [0.; 3]).unwrap(),
        MaterialPair::new(props, props),
        &[0.; N * N * N],
        VoxelMaterialConfig {
            gravity,
            pressure: PressureSettings {
                relative_residual: 1e-10,
                absolute_residual: 1e-12,
                divergence_limit: 1e-7,
                max_iterations: 2000,
            },
            memory_limit: limit,
        },
        VoxelMaterialPhysics {
            periodic_axes,
            no_slip_walls: walls,
            momentum_transport: MomentumTransport::Centered,
            ..Default::default()
        },
        backend,
    )
    .unwrap()
}

fn channel() -> Channel {
    Channel::new_channel(make(Backend::Multigrid, 2., 1, MEMORY)).unwrap()
}

fn wave(a: Axis, [x, y, z]: [usize; 3]) -> f64 {
    // Counter-rotating cells in XZ. Each component is constant along its own axis.
    let k = std::f64::consts::TAU / N as f64;
    let envelope = (k * (y as f64 + 0.5)).sin();
    match a {
        Axis::X => envelope * (k * (z as f64 + 0.5)).sin(),
        Axis::Y => 0.,
        Axis::Z => -envelope * (k * (x as f64 + 0.5)).sin(),
    }
}

fn close(a: f64, b: f64) {
    assert!((a - b).abs() <= 2e-9 * (1. + b.abs()), "{a} vs {b}")
}

fn field(c: &Channel) -> [Vec<f64>; 3] {
    AXES.map(|a| c.state().velocity(a).to_vec())
}

#[test]
fn rejected_initialization_keeps_each_face_and_wraps_the_seam() {
    let mut c = channel();
    c.initialize_channel_velocity(|axis, p| {
        if axis != Axis::Y {
            assert!(p[if axis == Axis::X { 0 } else { 2 }] < N);
        }
        wave(axis, p)
    })
    .unwrap();
    let accepted = field(&c);
    let grid = c.state().geometry();
    for d in [0, 2] {
        for j in 0..N {
            let mut p = [0, j, 0];
            let left = grid.face_index(AXES[d], p).unwrap();
            p[d] = N;
            assert_eq!(
                accepted[d][left],
                accepted[d][grid.face_index(AXES[d], p).unwrap()]
            );
        }
    }
    assert!(matches!(
        c.initialize_channel_velocity(|_, _| f64::NAN),
        Err(Error::ArithmeticFailure)
    ));
    assert!(matches!(
        c.initialize_channel_velocity(|_, _| 1.),
        Err(Error::InvalidSettings)
    ));
    assert!(matches!(
        c.initialize_channel_velocity(|a, p| if a == Axis::X { p[0] as f64 } else { 0. }),
        Err(Error::Divergence { .. })
    ));
    assert_eq!(field(&c), accepted);
    c.step_channel(DT, |_| false).unwrap();
    assert!(matches!(
        c.initialize_channel_velocity(|_, _| 0.),
        Err(Error::InvalidSettings)
    ));
    assert!(matches!(
        c.enable_channel_wale(0.5),
        Err(Error::InvalidSettings)
    ));
}

#[test]
fn exact_shear_equilibrium_has_no_eddy_viscosity_in_any_orientation() {
    for d in 0..3 {
        let t = (d + 2) % 3;
        let mut c = Channel::new_channel(make(Backend::Multigrid, 2., d, MEMORY)).unwrap();
        let h = 2. / N as f64;
        c.initialize_channel_velocity(|a, p| {
            let y = h * (p[d] as f64 + 0.5);
            if a == AXES[t] {
                5. * (y * (2. - y) + h * h / 4.)
            } else {
                0.
            }
        })
        .unwrap();
        let initial = field(&c);
        c.enable_channel_wale(0.5).unwrap();
        for _ in 0..5 {
            let r = c.step_channel(DT, |_| false).unwrap();
            let v = r.viscosity;
            for f in v.domain_wall_force_n[d] {
                close(f[t], 8.);
            }
            close(v.dissipation, 16. * (10. / 3. + 10. * h * h / 6.));
            assert_eq!(c.channel_eddy_viscosity().unwrap().max_m2_s, 0.);
            for (a, b) in field(&c).iter().flatten().zip(initial.iter().flatten()) {
                close(*a, *b)
            }
        }
    }
}

#[test]
fn wale_storage_is_charged_before_enable_and_rejection_is_atomic() {
    let size = make(Backend::Multigrid, 2., 1, MEMORY).allocated_bytes();
    let limit = size + 8 * N * N * N - 1;
    let mut c = Channel::new_channel(make(Backend::Multigrid, 2., 1, limit)).unwrap();
    assert!(matches!(
        c.enable_channel_wale(0.5),
        Err(Error::BufferLimit { .. })
    ));
    c.step_channel(DT, |_| false).unwrap();
    assert_eq!(c.channel_eddy_viscosity(), None);
    let mut c = channel();
    for cw in [0., -0.5, f64::NAN, f64::INFINITY] {
        assert!(matches!(
            c.enable_channel_wale(cw),
            Err(Error::InvalidSettings)
        ));
    }
    c.enable_channel_wale(0.5).unwrap();
    assert!(matches!(
        c.enable_channel_wale(0.5),
        Err(Error::InvalidSettings)
    ));
}

fn active(backend: Backend, rho: f64, cw: f64) -> Channel {
    let mut c = Channel::new_channel(make(backend, rho, 1, MEMORY)).unwrap();
    if cw != 0. {
        c.enable_channel_wale(cw).unwrap();
    }
    if backend.is_cuda() {
        c.enable_cuda_viscosity(MEMORY).unwrap();
    }
    c.initialize_channel_velocity(wave).unwrap();
    c
}

#[test]
fn turbulent_mixing_increases_dissipation_and_preserves_density_scaling() {
    let mut a = active(Backend::Multigrid, 1., 0.);
    let mut b = active(Backend::Multigrid, 1., 0.5);
    let mut c = active(Backend::Multigrid, 3., 0.5);
    let mut double = active(Backend::Multigrid, 1., 1.);
    let (va, vb, vc) = (
        a.step_channel(DT, |_| false).unwrap().viscosity,
        b.step_channel(DT, |_| false).unwrap().viscosity,
        c.step_channel(DT, |_| false).unwrap().viscosity,
    );
    double.step_channel(DT, |_| false).unwrap();
    let nu = b.channel_eddy_viscosity().unwrap();
    assert!(nu.mean_m2_s > 0. && nu.max_m2_s > nu.mean_m2_s);
    close(
        4. * nu.mean_m2_s,
        double.channel_eddy_viscosity().unwrap().mean_m2_s,
    );
    assert!(vb.dissipation > va.dissipation && vb.spectral_bound > va.spectral_bound);
    assert!(vb.identity_error <= vb.arithmetic_budget && vb.work_error <= vb.work_budget);
    close(vb.dissipation * 3., vc.dissipation);
    close(vb.spectral_bound, vc.spectral_bound);
    assert_ne!(field(&a), field(&b));
    for (x, y) in field(&b).iter().flatten().zip(field(&c).iter().flatten()) {
        close(*x, *y);
    }
}

#[test]
fn rejected_trial_retains_only_accepted_statistics_and_rebuilds_the_coefficient() {
    let mut c = active(Backend::Multigrid, 1., 1.);
    assert!(c.channel_eddy_viscosity().is_none());
    c.step_channel(DT, |_| false).unwrap();
    let report = c.channel_eddy_viscosity();
    let state = field(&c);
    for stop in [Stage::Viscosity, Stage::Projection, Stage::BeforeCommit] {
        assert!(matches!(
            c.step_channel(0.005, |s| s == stop),
            Err(Error::Cancelled)
        ));
        assert_eq!(c.state().generation(), 1);
        assert_eq!(c.channel_eddy_viscosity(), report);
        assert_eq!(field(&c), state);
    }
    let r = c.step_channel(0.1, |_| false).unwrap();
    assert!(r.attempts > 1);
    let mut control = active(Backend::Multigrid, 1., 1.);
    control.step_channel(DT, |_| false).unwrap();
    control.step_channel(r.dt, |_| false).unwrap();
    assert_eq!(field(&c), field(&control));
    assert_eq!(c.channel_eddy_viscosity(), control.channel_eddy_viscosity());
}

#[test]
#[cfg_attr(not(feature = "cuda"), ignore = "needs a CUDA device")]
fn cuda_and_cpu_agree_on_channel_stresses_and_velocity() {
    let mut a = active(Backend::Multigrid, 2., 0.5);
    let mut b = active(Backend::CudaMultigrid, 2., 0.5);
    for _ in 0..5 {
        let va = a.step_channel(DT, |_| false).unwrap().viscosity;
        let vb = b.step_channel(DT, |_| false).unwrap().viscosity;
        close(va.dissipation, vb.dissipation);
        close(va.spectral_bound, vb.spectral_bound);
        close(
            a.channel_eddy_viscosity().unwrap().mean_m2_s,
            b.channel_eddy_viscosity().unwrap().mean_m2_s,
        );
        for (x, y) in va.domain_wall_force_n[1]
            .iter()
            .flatten()
            .zip(vb.domain_wall_force_n[1].iter().flatten())
        {
            close(*x, *y);
        }
        for (x, y) in field(&b).iter().flatten().zip(field(&a).iter().flatten()) {
            close(*x, *y);
        }
    }
}

#[test]
fn modal_pressure_matches_the_ordinary_channel_on_every_face() {
    for cw in [0., 0.5] {
        let mut pcg = active(Backend::Multigrid, 2., cw);
        let mut direct = active(Backend::Cpu, 2., cw);
        direct.enable_channel_modes().unwrap();
        assert!(matches!(
            direct.enable_channel_modes(),
            Err(Error::InvalidSettings)
        ));
        assert!(matches!(
            direct.step_channel(DT, |s| s == Stage::Projection),
            Err(Error::Cancelled)
        ));
        for _ in 0..5 {
            let a = pcg.step_channel(DT, |_| false).unwrap();
            let b = direct.step_channel(DT, |_| false).unwrap();
            assert_eq!(b.projection.pressure.iterations, 1);
            assert!(b.projection.actual_divergence_max < 1e-11);
            close(a.viscosity.dissipation, b.viscosity.dissipation);
            for (&x, &y) in field(&pcg)
                .iter()
                .flatten()
                .zip(field(&direct).iter().flatten())
            {
                close(x, y);
            }
            for (&x, &y) in pcg
                .state()
                .pressure()
                .unwrap()
                .iter()
                .zip(direct.state().pressure().unwrap())
            {
                close(x, y);
            }
        }
        assert!(matches!(
            pcg.enable_channel_modes(),
            Err(Error::InvalidSettings)
        ));
    }
}

#[test]
fn modal_allocation_failure_keeps_the_existing_solver() {
    let size = make(Backend::Cpu, 2., 1, MEMORY).allocated_bytes();
    let mut flow = Channel::new_channel(make(Backend::Cpu, 2., 1, size)).unwrap();
    flow.initialize_channel_velocity(wave).unwrap();
    assert!(matches!(
        flow.enable_channel_modes(),
        Err(Error::BufferLimit { .. })
    ));
    let r = flow.step_channel(DT, |_| false).unwrap();
    assert!(r.projection.pressure.iterations > 1);
}

fn bulk(flow: &Channel, d: usize) -> f64 {
    let g = flow.state().geometry();
    let mut result = 0.;
    for z in 0..N {
        for y in 0..N {
            for x in 0..N {
                result += flow.state().velocity(AXES[d])[g.face_index(AXES[d], [x, y, z]).unwrap()];
            }
        }
    }
    result / (N * N * N) as f64
}

#[test]
fn slowing_uniform_flow_preserves_a_target_smaller_than_roundoff_in_the_change() {
    for target in [2_f64.powi(-56), -2_f64.powi(-56)] {
        let props = MaterialProperties::new(1., 0.).unwrap();
        let sim = with_properties(Backend::Cpu, props, 1, MEMORY, 0.);
        let mut flow = Channel::new_channel(sim).unwrap();
        flow.initialize_channel_velocity(|a, _| if a == Axis::X { 1. } else { 0. })
            .unwrap();
        let r = flow
            .step_channel_at_bulk_speed(DT, Axis::X, target, |_| false)
            .unwrap();
        assert_eq!(bulk(&flow, 0), target);
        assert_eq!(r.impulse_ns[0], -8.);
        assert_eq!(r.work_j, -4.);
    }
}

#[test]
fn constant_flow_closes_momentum_and_work_in_both_tangents_and_signs() {
    let mut with_gravity = channel();
    assert!(matches!(
        with_gravity.step_channel_at_bulk_speed(DT, Axis::X, 1., |_| false),
        Err(Error::InvalidSettings)
    ));
    for normal in 0..3 {
        for (d, axis) in AXES.iter().copied().enumerate() {
            let mut c =
                Channel::new_channel(simulation(Backend::Multigrid, 2., normal, MEMORY, 0.))
                    .unwrap();
            c.enable_channel_modes().unwrap();
            if d == normal {
                assert!(matches!(
                    c.step_channel_at_bulk_speed(DT, axis, 1., |_| false),
                    Err(Error::InvalidSettings)
                ));
                continue;
            }
            assert!(matches!(
                c.step_channel_at_bulk_speed(DT, axis, f64::NAN, |_| false),
                Err(Error::InvalidSettings)
            ));
            let mass = 16.;
            for target in [0.3, 0.3, -0.2, 0.] {
                let start = bulk(&c, d);
                let r = c
                    .step_channel_at_bulk_speed(DT, axis, target, |_| false)
                    .unwrap();
                let change = r.impulse_ns[d] / mass;
                let shear = r.step.viscosity.domain_wall_force_n[normal];
                close(bulk(&c, d), target);
                close(
                    mass * (target - start),
                    r.impulse_ns[d] - r.step.dt * (shear[0][d] + shear[1][d]),
                );
                close(r.work_j, r.impulse_ns[d] * (target - 0.5 * change));
                for k in 0..3 {
                    if k != d {
                        assert_eq!(r.impulse_ns[k], 0.);
                    }
                }
            }
        }
    }
}

#[test]
fn feedback_uses_only_the_successful_trial() {
    let setup = || {
        let mut c = Channel::new_channel(simulation(Backend::Cpu, 2., 1, MEMORY, 0.)).unwrap();
        c.initialize_channel_velocity(wave).unwrap();
        c.enable_channel_modes().unwrap();
        c.enable_channel_wale(1.).unwrap();
        c
    };
    let mut c = setup();
    let initial = field(&c);
    for stop in [Stage::Gravity, Stage::Projection, Stage::BeforeCommit] {
        assert!(matches!(
            c.step_channel_at_bulk_speed(DT, Axis::X, 0.3, |s| s == stop),
            Err(Error::Cancelled)
        ));
        assert_eq!(field(&c), initial);
        assert!(c.channel_eddy_viscosity().is_none());
    }
    let r = c
        .step_channel_at_bulk_speed(0.1, Axis::X, 0.3, |_| false)
        .unwrap();
    assert!(r.step.attempts > 1);
    close(bulk(&c, 0), 0.3);
    let mut replay = setup();
    let exact = replay
        .step_channel_at_bulk_speed(r.step.dt, Axis::X, 0.3, |_| false)
        .unwrap();
    assert_eq!(field(&replay), field(&c));
    assert_eq!(r.impulse_ns, exact.impulse_ns);
    assert_eq!(r.work_j, exact.work_j);
}
