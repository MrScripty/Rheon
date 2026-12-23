//! Laminar startup of a single fluid between parallel, stationary plates.
//! Compare the developed solution under equivalent acceleration and end pressures.
use rheon::{
    Axis, GridGeometry, PressureSettings,
    voxel_material::{
        Inflow, MaterialPair, MaterialProperties, MomentumTransport, NoSlipWalls, OpenBoundaries,
        OpenFace, OpenMomentum, PressureBackend, VoxelMaterialConfig, VoxelMaterialError,
        VoxelMaterialPhysics, VoxelMaterialSimulation as Simulation,
    },
};
use std::f64::consts::PI;

const RHO: f64 = 2.;
const MU: f64 = 0.2;
const NU: f64 = MU / RHO;
const LENGTH: f64 = 4.;
const HEIGHT: f64 = 1.;
const WIDTH: f64 = 1.;
const END: f64 = 0.3125;
const DROP_PA: f64 = 2.;
const G: f64 = DROP_PA / (RHO * LENGTH);
const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const RESERVOIR: Inflow = Inflow {
    liquid_fraction: 1.,
    temperature_kelvin: 300.,
};

fn pressure(pressure_pa: f64) -> OpenFace {
    OpenFace::Pressure {
        pressure_pa,
        inflow: RESERVOIR,
    }
}

#[derive(Clone, Copy, Debug)]
enum Drive {
    Pressure,
    Developed,
    Body,
    Plug { inlet: usize },
}

const TARGET: f64 = 0.25;
const RAMP: f64 = 0.125;
const BACK_PRESSURE: f64 = 0.75;

fn simulation(n: usize, drive: Drive, backend: PressureBackend) -> Simulation {
    channel(n, drive, backend, 0, [DROP_PA, 0.])
}

fn channel(
    n: usize,
    drive: Drive,
    backend: PressureBackend,
    axial: usize,
    ends: [f64; 2],
) -> Simulation {
    let normal = (axial + 1) % 3;
    let span = (axial + 2) % 3;
    let mut counts = [n as u64; 3];
    counts[span] = 4;
    let mut spacing = [HEIGHT / n as f64; 3];
    spacing[axial] = LENGTH / n as f64;
    spacing[span] = WIDTH / 4.;
    let grid = GridGeometry::new(counts, spacing, [0.; 3]).unwrap();
    let mut open = OpenBoundaries::default();
    let mut walls = NoSlipWalls::default();
    walls.0[normal] = [true; 2];
    let mut periodic = [false; 3];
    periodic[span] = true;
    let mut gravity = [0.; 3];
    match drive {
        Drive::Pressure | Drive::Developed => open.0[axial] = ends.map(|p| Some(pressure(p))),
        Drive::Body => {
            gravity[axial] = (ends[0] - ends[1]) / (RHO * LENGTH);
            periodic[axial] = true;
        }
        Drive::Plug { inlet } => {
            walls = NoSlipWalls::default();
            open.0[axial][inlet] = Some(OpenFace::VelocityInlet {
                speed_m_s: TARGET,
                inflow: RESERVOIR,
            });
            open.0[axial][1 - inlet] = Some(pressure(BACK_PRESSURE));
        }
    }
    let mut sim = build(
        &grid,
        &vec![1.; grid.cell_len()],
        gravity,
        VoxelMaterialPhysics {
            open_boundaries: open,
            periodic_axes: periodic,
            no_slip_walls: walls,
            momentum_transport: MomentumTransport::Centered,
            ..Default::default()
        },
        backend,
    );
    assert_eq!(sim.state().developed_pressure_axis(), None);
    if matches!(drive, Drive::Developed) {
        sim.enable_developed_pressure_ends().unwrap();
        assert_eq!(sim.state().developed_pressure_axis(), Some(AXES[axial]));
    }
    sim
}

fn build(
    grid: &GridGeometry,
    fractions: &[f64],
    gravity: [f64; 3],
    physics: VoxelMaterialPhysics<'_>,
    backend: PressureBackend,
) -> Simulation {
    let fluid = MaterialProperties::new(RHO, MU).unwrap();
    Simulation::new_with_pressure_backend(
        grid.clone(),
        MaterialPair::new(fluid, fluid),
        fractions,
        VoxelMaterialConfig {
            gravity,
            pressure: PressureSettings {
                relative_residual: 1e-11,
                absolute_residual: 1e-12,
                divergence_limit: 1e-8,
                max_iterations: 2000,
            },
            memory_limit: 16 << 20,
        },
        physics,
        backend,
    )
    .unwrap()
}

#[derive(Debug)]
struct Reference {
    mean: f64,
    shear: f64,
    impulse_per_area: f64,
}

// Solve u_t = G + nu u_yy, u(0,t) = u(H,t) = u(y,0) = 0.
// Subtract the odd sine modes of the steady parabola. Integrating over
// the gap gives the mean speed, differentiating at y=0 gives shear on
// one plate. The constant in the shear integral uses sum_odd m^-4 = pi^4/96.
fn exact(t: f64) -> Reference {
    let mut m2 = 0.;
    let mut m4 = 0.;
    for m in (1..64).step_by(2) {
        let q = (m as f64 * PI).powi(2);
        let decay = (-NU * q * t / HEIGHT.powi(2)).exp();
        m2 += decay / q;
        m4 += decay / q.powi(2);
    }
    Reference {
        mean: G * HEIGHT.powi(2) / NU * (1. / 12. - 8. * m4),
        shear: RHO * G * HEIGHT * (0.5 - 4. * m2),
        impulse_per_area: RHO * G * HEIGHT * (0.5 * t - 4. * HEIGHT.powi(2) / NU * (1. / 96. - m4)),
    }
}

// Relative L² error against the odd-mode solution at every axial face.
// This detects profile distortions that integrate to zero in the mean.
fn profile_error(sim: &Simulation, t: f64) -> f64 {
    let state = sim.state();
    let [nx, ny, _] = state.geometry().counts();
    let mut error = 0.;
    let mut scale = 0.;
    for (i, row) in state.velocity(Axis::X).chunks_exact(nx + 1).enumerate() {
        let y = ((i % ny) as f64 + 0.5) / ny as f64;
        let mut value = 0.5 * y * (1. - y);
        for m in (1..64).step_by(2) {
            let k = m as f64 * PI;
            let decay = (-NU * k * k * t / HEIGHT.powi(2)).exp();
            value -= 4. * (k * y).sin() * decay / k.powi(3);
        }
        let target = G * HEIGHT.powi(2) * value / NU;
        for &u in row {
            error += (u - target).powi(2);
            scale += target.powi(2);
        }
    }
    (error / scale).sqrt()
}

// Integrate each cell once. Physical openings contribute half a face
// volume and the two ends of a periodic seam together contribute one.
fn mean_speed(sim: &Simulation) -> f64 {
    let state = sim.state();
    let grid = state.geometry();
    let [nx, _, _] = grid.counts();
    let total: f64 = state
        .velocity(Axis::X)
        .chunks_exact(nx + 1)
        .flat_map(|row| row.windows(2))
        .map(|pair| 0.5 * (pair[0] + pair[1]))
        .sum();
    total / grid.cell_len() as f64
}

fn pressure_drop(sim: &Simulation) -> f64 {
    let state = sim.state();
    let [nx, ny, nz] = state.geometry().counts();
    // Extrapolate the average gradient between the outermost cell centres.
    let sum: f64 = state
        .pressure()
        .unwrap()
        .chunks_exact(nx)
        .map(|row| row[0] - row[nx - 1])
        .sum();
    sum / (ny * nz) as f64 * nx as f64 / (nx - 1) as f64
}

#[derive(Clone, Copy, Debug, Default)]
struct Errors {
    mean: f64,
    profile: f64,
    shear: f64,
    impulse: f64,
    drop: f64,
}

fn check_closure(a: &OpenMomentum) {
    for d in 0..3 {
        assert!(a.closure_ns[d].abs() < 1e-10, "{a:?}");
        assert!(a.operator_residual_ns[d].abs() < 1e-10, "{a:?}");
        assert!(a.residual_ns[d].abs() < 1e-10, "{a:?}");
    }
}

// For a fully developed flow, pressure is affine between the imposed ends.
// Check every pressure sample, including the two half-cell offsets, and
// both transverse velocity components throughout startup.
fn check_developed(sim: &Simulation, a: &OpenMomentum, axial: usize, ends: [f64; 2], dt: f64) {
    let state = sim.state();
    assert_eq!(state.developed_pressure_axis(), Some(AXES[axial]));
    assert_eq!(a.pressure_pa[axial], ends);
    assert_eq!(a.pressure_face_pa[axial], ends);
    for (side, pressure) in ends.into_iter().enumerate() {
        let sign = if side == 0 { 1. } else { -1. };
        let impulse = sign * dt * HEIGHT * WIDTH * pressure;
        assert!((a.pressure_ns[axial][side] - impulse).abs() < 1e-12);
        assert!(a.viscosity_trace_ns[axial][side].abs() < 1e-10);
        assert!(a.viscosity_ns[axial][side].abs() < 1e-10);
    }
    let counts = state.geometry().counts();
    let stride = counts[..axial].iter().product::<usize>();
    for (i, &p) in state.pressure().unwrap().iter().enumerate() {
        let x = ((i / stride % counts[axial]) as f64 + 0.5) / counts[axial] as f64;
        let expected = ends[0] + (ends[1] - ends[0]) * x;
        assert!((p - expected).abs() < 1e-8, "{i}: {p} vs {expected}");
    }
    for (d, axis) in AXES.into_iter().enumerate() {
        assert!(a.dual_exterior_ns[d].abs() < 1e-10);
        assert!(a.transport_ns[d].abs() < 1e-10);
        assert_eq!(a.dual_blocked_ns[d], 0.);
        if d != axial {
            assert!(state.velocity(axis).iter().all(|speed| speed.abs() < 1e-10));
        }
    }
}

fn evolve(n: usize, drive: Drive, backend: PressureBackend) -> [Errors; 2] {
    let mut sim = simulation(n, drive, backend);
    // Bound nu dt / dy², including the coarse-grid 3D viscous limit.
    let steps = (n * n / 2).max(16);
    let dt = END / steps as f64;
    let mut impulse = 0.;
    let mut budget = 0.;
    let mut peak = 0_f64;
    let mut errors = [Errors::default(); 2];
    let target_pressure = if matches!(drive, Drive::Body) {
        0.
    } else {
        DROP_PA
    };
    for step in 1..=steps {
        let report = if matches!(drive, Drive::Pressure | Drive::Developed) {
            let (step, audit) = sim.step_with_open_momentum(dt, |_| false).unwrap();
            check_closure(&audit);
            if matches!(drive, Drive::Developed) {
                check_developed(&sim, &audit, 0, [DROP_PA, 0.], dt);
            }
            assert_eq!(audit.pressure_face_pa[0], [DROP_PA, 0.]);
            assert_eq!(audit.pressure_pa[0], [DROP_PA, 0.]);
            assert!((audit.pressure_ns[0][0] - dt * DROP_PA * HEIGHT * WIDTH).abs() < 1e-12);
            assert!((audit.momentum_before_ns[0] - budget).abs() < 1e-10);
            let wall = step.viscosity.domain_wall_force_n[1];
            assert!((audit.wall_shear_ns[0] + dt * (wall[0][0] + wall[1][0])).abs() < 1e-12);
            step
        } else {
            sim.step(dt, |_| false).unwrap()
        };
        assert_eq!(report.dt, dt);
        let wall = report.viscosity.domain_wall_force_n[1];
        assert!((wall[0][0] - wall[1][0]).abs() < 1e-10);
        let shear = (wall[0][0] + wall[1][0]) / (2. * LENGTH * WIDTH);
        impulse += shear * dt;
        let mean = mean_speed(&sim);
        let pressure = pressure_drop(&sim);
        let ends = report.transport.open_exchange[0];
        let convection: f64 = ends
            .iter()
            .map(|end| end.momentum_in_kg_m_s[0] - end.momentum_out_kg_m_s[0])
            .sum();
        // Pressure times inlet area equals the total equivalent body force.
        // Zero prescribed viscous normal traction on both pressure openings.
        budget += (DROP_PA * HEIGHT * WIDTH - wall[0][0] - wall[1][0]) * dt + convection;
        let residual = RHO * LENGTH * WIDTH * HEIGHT * mean - budget;
        assert!(
            residual.abs() < 1e-10,
            "{drive:?} n={n} step={step} residual={residual:e}"
        );
        peak = peak.max(residual.abs());
        if step == steps / 2 || step == steps {
            let a = exact(report.time);
            // The solver reports the force applied by explicit viscosity
            // during this interval, sampled before the pressure update.
            let initial = exact(report.interval_start);
            let relative = Errors {
                mean: mean / a.mean - 1.,
                profile: profile_error(&sim, report.time),
                shear: shear / initial.shear - 1.,
                impulse: impulse / a.impulse_per_area - 1.,
                drop: (pressure - target_pressure) / DROP_PA,
            };
            errors[usize::from(step == steps)] = relative;
            eprintln!(
                "CHANNEL n={n} steps={steps} drive={drive:?} backend={backend:?} t={} mean={mean:.8e} shear={shear:.8e} impulse={impulse:.8e} pressure={pressure:.8e} relative={relative:?} balance={peak:.3e}",
                report.time
            );
        }
    }
    assert_eq!(sim.state().time(), END);
    errors
}

#[test]
fn transient_pressure_driven_and_periodic_channel_loads_refine() {
    for (drive, limits) in [
        (Drive::Body, [0.013, 0.016, 0.053, 1e-10]),
        (Drive::Developed, [0.013, 0.016, 0.053, 1e-9]),
        (Drive::Pressure, [0.020, 0.042, 0.073, 0.013]),
    ] {
        let runs = [4, 8, 16].map(|n| evolve(n, drive, PressureBackend::Multigrid));
        for index in [0, 1] {
            for pair in runs.windows(2) {
                let coarse = pair[0][index];
                let fine = pair[1][index];
                assert!(fine.mean.abs() < 0.6 * coarse.mean.abs());
                assert!(fine.shear.abs() < 0.6 * coarse.shear.abs());
                assert!(fine.impulse.abs() < 0.6 * coarse.impulse.abs());
            }
            let fine = runs[2][index];
            assert!(fine.mean.abs() < limits[0]);
            // Reservoir traction permits end effects. The analytic profile
            // applies to periodic flow and ideal developed sections.
            if matches!(drive, Drive::Body | Drive::Developed) {
                assert!(fine.profile < 0.014);
                assert!(fine.profile < 0.35 * runs[1][index].profile);
            }
            assert!(fine.shear.abs() < limits[1]);
            assert!(fine.impulse.abs() < limits[2]);
            assert!(fine.drop.abs() < limits[3]);
        }
    }
}

#[test]
fn rotated_developed_ends_match_every_periodic_velocity_and_wall_load() {
    // All three spacings differ. Include a nonzero common pressure and
    // reverse the stream in the second orientation.
    for (axial, ends) in [(1, [3., 1.]), (2, [1., 3.])] {
        let backend = PressureBackend::Multigrid;
        let mut flow = channel(8, Drive::Developed, backend, axial, ends);
        let mut periodic = channel(8, Drive::Body, backend, axial, ends);
        let normal = (axial + 1) % 3;
        let dt = END / 32.;
        let mut peak_speed = 0_f64;
        let mut peak_load = 0_f64;
        let mut impulse = 0.;
        for _ in 0..32 {
            let (step, audit) = flow.step_with_open_momentum(dt, |_| false).unwrap();
            let control = periodic.step(dt, |_| false).unwrap();
            assert_eq!(step.dt, dt);
            assert_eq!(control.dt, dt);
            check_closure(&audit);
            check_developed(&flow, &audit, axial, ends, dt);
            for axis in AXES {
                let u = flow.state().velocity(axis);
                let reference = periodic.state().velocity(axis);
                for (a, b) in u.iter().zip(reference) {
                    peak_speed = peak_speed.max((a - b).abs());
                }
            }
            impulse += dt * (ends[0] - ends[1]) * HEIGHT * WIDTH;
            for side in 0..2 {
                let load = step.viscosity.domain_wall_force_n[normal][side][axial];
                let expected = control.viscosity.domain_wall_force_n[normal][side][axial];
                peak_load = peak_load.max((load - expected).abs());
                impulse -= dt * load;
            }
            assert!((audit.momentum_after_ns[axial] - impulse).abs() < 1e-10);
        }
        eprintln!(
            "ROTATED axial={axial} ends={ends:?} max_velocity_error={peak_speed:e} max_force_error={peak_load:e}"
        );
        assert!(peak_speed < 1e-10 && peak_load < 1e-10);
        assert!(impulse * (ends[0] - ends[1]) > 0.);
    }
}

#[test]
fn developed_ends_reject_invalid_channels_without_changing_the_state() {
    let reject = |mut sim: Simulation| {
        let generation = sim.state().generation();
        assert_eq!(
            sim.enable_developed_pressure_ends(),
            Err(VoxelMaterialError::UnsupportedDevelopedEnds)
        );
        assert_eq!(sim.state().developed_pressure_axis(), None);
        assert_eq!(sim.state().generation(), generation);
    };
    let backend = PressureBackend::Multigrid;
    reject(simulation(4, Drive::Plug { inlet: 0 }, backend));
    reject(simulation(4, Drive::Body, backend));
    let mut started = simulation(4, Drive::Pressure, backend);
    started.step(0.001, |_| false).unwrap();
    reject(started);

    let grid = GridGeometry::new([4; 3], [0.25; 3], [0.; 3]).unwrap();
    let pure = vec![1.; grid.cell_len()];
    let mut mixed = pure.clone();
    mixed[3] = 0.5;
    let solid = rheon::SolidBox::new(&grid, [1; 3], [3; 3]).unwrap();
    let mut pair = OpenBoundaries::default();
    pair.0[0] = [Some(pressure(1.)), Some(pressure(0.))];
    let mut extra = pair;
    extra.0[2][0] = Some(pressure(0.));
    let mut missing = pair;
    missing.0[0][1] = None;
    let mut backflow = pair;
    backflow.0[0][1] = Some(OpenFace::Pressure {
        pressure_pa: 0.,
        inflow: Inflow {
            liquid_fraction: 0.,
            ..RESERVOIR
        },
    });
    for (open_boundaries, fractions, solid_box) in [
        (pair, &pure, Some(solid)),
        (pair, &mixed, None),
        (extra, &pure, None),
        (missing, &pure, None),
        (backflow, &pure, None),
    ] {
        reject(build(
            &grid,
            fractions,
            [0.; 3],
            VoxelMaterialPhysics {
                open_boundaries,
                solid_box,
                ..Default::default()
            },
            backend,
        ));
    }
}

// Uniform plug with free-slip transverse walls. In the absence of drag,
// p_in - p_out = rho L dU/dt. Integrate over each accepted interval to
// test the pressure response independently of the pointwise ramp sample.
fn check_ramp(inlet: usize, steps: usize, backend: PressureBackend) {
    let n = 8;
    let mut sim = simulation(n, Drive::Plug { inlet }, backend);
    sim.enable_inlet_ramp(RAMP).unwrap();
    let sign = if inlet == 0 { 1. } else { -1. };
    let dt = RAMP / steps as f64;
    let mut impulse = 0.;
    let mut volume = 0.;
    let mut peak_pressure_error = 0_f64;
    let mut peak_velocity_error = 0_f64;
    let speed = |k: usize| {
        let s = (k as f64 / steps as f64).min(1.);
        TARGET * (3. * s.powi(2) - 2. * s.powi(3))
    };
    for k in 1..=steps + steps / 2 {
        let (report, audit) = sim.step_with_open_momentum(dt, |_| false).unwrap();
        assert_eq!(report.dt, dt);
        let current = speed(k);
        let start = speed(k - 1);
        let drop = RHO * LENGTH * (current - start) / dt;
        // The inlet pressure for the impulse is half a cell in from the
        // extrapolated face. The prescribed half cell accelerates separately.
        let near = BACK_PRESSURE + drop * (1. - 0.5 / n as f64);
        assert!((audit.pressure_pa[0][inlet] - near).abs() < 1e-7);
        assert!((audit.pressure_face_pa[0][inlet] - BACK_PRESSURE - drop).abs() < 1e-7);
        assert_eq!(audit.pressure_face_pa[0][1 - inlet], BACK_PRESSURE);
        assert_eq!(audit.pressure_pa[0][1 - inlet], BACK_PRESSURE);
        let change = sign * RHO * LENGTH * HEIGHT * WIDTH * (current - start);
        assert!((audit.prescribed_change_ns[0] - change * 0.5 / n as f64).abs() < 1e-10);
        let applied = audit.pressure_ns[0].iter().sum::<f64>() + audit.prescribed_change_ns[0];
        assert!((applied - change).abs() < 1e-9);
        check_closure(&audit);
        for (i, &p) in sim.state().pressure().unwrap().iter().enumerate() {
            let x = ((i % n) as f64 + 0.5) / n as f64;
            let expected = BACK_PRESSURE + drop * if inlet == 0 { 1. - x } else { x };
            peak_pressure_error = peak_pressure_error.max((p - expected).abs());
        }
        impulse += pressure_drop(&sim) * dt * HEIGHT * WIDTH;
        assert!((impulse - sign * RHO * LENGTH * HEIGHT * WIDTH * current).abs() < 1e-8);
        for axis in [Axis::X, Axis::Y, Axis::Z] {
            let expected = if axis == Axis::X { sign * current } else { 0. };
            for &u in sim.state().velocity(axis) {
                peak_velocity_error = peak_velocity_error.max((u - expected).abs());
            }
        }
        let exchange = report.transport.open_exchange[0];
        let actual = exchange[inlet].volume_in_m3[0];
        assert!((actual - start * HEIGHT * WIDTH * dt).abs() < 1e-11);
        assert!((exchange[1 - inlet].volume_out_m3[0] - actual).abs() < 1e-11);
        volume += actual;
    }
    // The integral of smoothstep on [0,1] is 1/2. Uniform left samples
    // miss half one terminal increment by reflection symmetry.
    let exact_volume = TARGET * HEIGHT * WIDTH * RAMP;
    let lag = TARGET * HEIGHT * WIDTH * dt / 2.;
    eprintln!(
        "RAMP inlet={inlet} steps={steps} backend={backend:?} velocity_error={peak_velocity_error:.4e} pressure_error={peak_pressure_error:.4e} impulse={impulse:.7e} volume={volume:.7e} lag={lag:.7e}"
    );
    assert!(peak_pressure_error < 1e-7 && peak_velocity_error < 1e-9);
    assert!((exact_volume - volume - lag).abs() < 1e-10);
}

#[test]
fn ramp_accelerates_a_plug_in_either_direction() {
    for inlet in [0, 1] {
        for steps in [16, 32] {
            check_ramp(inlet, steps, PressureBackend::Multigrid);
        }
    }
}

#[test]
#[ignore = "requires CUDA hardware and the cuda feature"]
fn cuda_pressure_reproduces_the_transient_channel_and_plug_ramp() {
    let backend = PressureBackend::CudaMultigrid;
    for drive in [Drive::Pressure, Drive::Developed] {
        let cpu = evolve(8, drive, PressureBackend::Multigrid);
        let gpu = evolve(8, drive, backend);
        for (a, b) in cpu.into_iter().zip(gpu) {
            assert!((a.mean - b.mean).abs() < 1e-9);
            assert!((a.profile - b.profile).abs() < 1e-9);
            assert!((a.shear - b.shear).abs() < 1e-9);
            assert!((a.impulse - b.impulse).abs() < 1e-9);
            assert!((a.drop - b.drop).abs() < 1e-9);
        }
    }
    for inlet in [0, 1] {
        check_ramp(inlet, 16, backend);
    }
}

// The antiderivative of the cubic ramp is s³ − s⁴/2 for s ≤ 1.
// After that, the traveled distance grows linearly at the target speed.
fn check_integrated_plug(axial: usize, inlet: usize, backend: PressureBackend) {
    let mut sim = channel(8, Drive::Plug { inlet }, backend, axial, [0.; 2]);
    let dt_unit = 1. / 512.;
    let duration = 16. * dt_unit;
    let sign = if inlet == 0 { 1. } else { -1. };
    let area = HEIGHT * WIDTH;
    let mass = RHO * LENGTH * area;
    let speed = |t: f64| {
        let s = (t / duration).min(1.);
        TARGET * s * s * (3. - 2. * s)
    };
    let distance = |t: f64| {
        let s = (t / duration).min(1.);
        TARGET * (duration * (s.powi(3) - 0.5 * s.powi(4)) + (t - duration).max(0.))
    };
    sim.enable_integrated_inlet_ramp(duration).unwrap();
    let mut volume = 0.;
    let mut impulse = 0.;
    let mut peak_volume_error = 0_f64;
    let mut peak_momentum_error = 0_f64;
    let mut peak_pressure_error = 0_f64;
    // Ends at ticks 1, 5, 8, 13, 17 and 19, crossing the end at 16.
    for ticks in [1., 4., 3., 5., 4., 2.] {
        let dt = ticks * dt_unit;
        let t = sim.state().time();
        let swept = distance(t + dt) - distance(t);
        let transferred = area * swept;
        let mean = swept / dt;
        let change = speed(t + dt) - speed(t);
        let drop = RHO * LENGTH * change / dt;
        let (step, a) = sim.step_with_open_momentum(dt, |_| false).unwrap();
        assert_eq!(step.dt, dt);
        check_closure(&a);
        let exchange = step.transport.open_exchange[axial];
        let input = exchange[inlet];
        let output = exchange[1 - inlet];
        let momentum = sign * RHO * transferred * mean;
        for v in [input.volume_in_m3[0], output.volume_out_m3[0]] {
            peak_volume_error = peak_volume_error.max((v - transferred).abs());
        }
        for p in [
            input.momentum_in_kg_m_s[axial],
            output.momentum_out_kg_m_s[axial],
        ] {
            peak_momentum_error = peak_momentum_error.max((p - momentum).abs());
        }
        assert_eq!(input.volume_out_m3, [0.; 2]);
        assert_eq!(output.volume_in_m3, [0.; 2]);
        assert!((step.phase_masses[0] - mass).abs() < 1e-11);
        assert_eq!(step.phase_masses[1], 0.);
        volume += input.volume_in_m3[0];
        // The acceleration from the accepted start to the endpoint sets
        // the pressure, even though transport uses the interval mean.
        let expected = BACK_PRESSURE + drop;
        peak_pressure_error =
            peak_pressure_error.max((a.pressure_face_pa[axial][inlet] - expected).abs());
        assert_eq!(a.pressure_pa[axial][1 - inlet], BACK_PRESSURE);
        let net = a.pressure_ns[axial].iter().sum::<f64>() + a.prescribed_change_ns[axial];
        assert!((net - sign * mass * change).abs() < 1e-10);
        impulse += net;
        assert!((a.momentum_before_ns[axial] - sign * mass * speed(t)).abs() < 1e-10);
        assert!((a.momentum_after_ns[axial] - impulse).abs() < 1e-10);
        for (d, axis) in AXES.into_iter().enumerate() {
            let expected = if d == axial { sign * speed(t + dt) } else { 0. };
            assert!(
                sim.state()
                    .velocity(axis)
                    .iter()
                    .all(|u| (u - expected).abs() < 1e-10)
            );
        }
    }
    let exact_volume = area * TARGET * (sim.state().time() - duration / 2.);
    eprintln!(
        "INTEGRATED axial={axial} inlet={inlet} backend={backend:?} volume={volume:e} impulse={impulse:e} volume_error={peak_volume_error:e} momentum_error={peak_momentum_error:e} pressure_error={peak_pressure_error:e}"
    );
    assert!(peak_volume_error < 1e-11 && peak_momentum_error < 1e-11);
    assert!(peak_pressure_error < 1e-7);
    assert!((volume - exact_volume).abs() < 1e-11);
    assert!((impulse - sign * mass * TARGET).abs() < 1e-10);
}

#[test]
fn integrated_plug_transports_the_exact_volume_on_all_six_sides() {
    for d in 0..3 {
        for side in [0, 1] {
            check_integrated_plug(d, side, PressureBackend::Multigrid);
        }
    }
}

#[test]
#[ignore = "requires CUDA hardware and the cuda feature"]
fn cuda_pressure_reproduces_the_integrated_plug_in_both_directions() {
    for inlet in [0, 1] {
        check_integrated_plug(2, inlet, PressureBackend::CudaMultigrid);
    }
}

#[test]
fn integrated_startup_requires_one_valid_ramp_before_stepping() {
    let new = |drive| simulation(4, drive, PressureBackend::Multigrid);
    let drive = Drive::Plug { inlet: 0 };
    let invalid = Err(VoxelMaterialError::InvalidInletRamp);
    let mut sim = new(drive);
    let target = sim.state().open_boundaries();
    let bytes = sim.allocated_bytes();
    let sample = Simulation::integrated_inlet_payload(sim.state().geometry()).unwrap();
    for t in [0., -1., f64::INFINITY, f64::NAN] {
        assert_eq!(sim.enable_integrated_inlet_ramp(t), invalid);
        assert_eq!(sim.state().open_boundaries(), target);
        assert_eq!(sim.inlet_ramp_duration_s(), None);
        assert!(!sim.uses_integrated_inlet_ramp());
        assert_eq!(sim.allocated_bytes(), bytes);
    }
    sim.enable_integrated_inlet_ramp(RAMP).unwrap();
    assert_eq!(sim.enable_integrated_inlet_ramp(1.), invalid);
    assert_eq!(sim.enable_inlet_ramp(1.), invalid);
    assert_eq!(sim.target_open_boundaries(), target);
    assert_eq!(sim.inlet_ramp_duration_s(), Some(RAMP));
    assert!(sim.uses_integrated_inlet_ramp());
    assert_eq!(sim.allocated_bytes(), bytes + sample);
    let mut legacy = new(drive);
    legacy.enable_inlet_ramp(RAMP).unwrap();
    assert_eq!(legacy.enable_integrated_inlet_ramp(1.), invalid);
    let mut started = new(drive);
    started.step(0.001, |_| false).unwrap();
    assert_eq!(started.enable_integrated_inlet_ramp(RAMP), invalid);
    assert_eq!(
        new(Drive::Pressure).enable_integrated_inlet_ramp(RAMP),
        invalid
    );
}
