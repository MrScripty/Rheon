//! Forced production steps on the same stationary bracket as the pressure
//! comparisons. Recover the velocity before projection from its pressure.
#[path = "../examples/support/pressure_geometry.rs"]
mod bracket;
use rheon::{
    Axis, CutCellGeometry,
    voxel_material::{
        ForcedCutSimulation as Forced, Inflow, MaterialPair, MaterialProperties, MomentumTransport,
        OpenBoundaries, OpenFace, PressureBackend, ThermalConfig, ThermalInput, VoxelConstituents,
        VoxelMaterialConfig as Config, VoxelMaterialError as Error,
        VoxelMaterialPhysics as Physics, VoxelMaterialSimulation as Simulation,
        VoxelMaterialStage as Stage,
    },
};
use std::array;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
type Fields = [Vec<f64>; 3];
const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const N: usize = 12;
const SOLID: f64 = 0.08778;
const RHO: f64 = 2.5;
const DT: f64 = 1. / 512.;
const G: [f64; 3] = [0.25, -0.5, 0.125];

fn config(gravity: [f64; 3]) -> Config {
    Config {
        gravity,
        pressure: bracket::SETTINGS,
        memory_limit: bracket::LIMIT,
    }
}

fn materials() -> MaterialPair {
    MaterialPair::new(
        MaterialProperties::new(8., 0.01).unwrap(),
        MaterialProperties::new(RHO, 0.002).unwrap(),
    )
}

fn model(cut: &CutCellGeometry, phase: f64, gravity: [f64; 3], physics: Physics<'_>) -> Simulation {
    Simulation::new_with_cut_cells(
        cut.geometry().clone(),
        materials(),
        &vec![phase; N.pow(3)],
        config(gravity),
        physics,
        PressureBackend::Multigrid,
        cut,
    )
    .unwrap()
}

fn acceleration(cut: &CutCellGeometry, field: impl Fn(usize, usize) -> f64) -> Fields {
    array::from_fn(|d| {
        let axis = AXES[d];
        let stride = N.pow(d as u32);
        cut.open_areas(axis)
            .iter()
            .enumerate()
            .map(|(f, &area)| {
                let plane = (f / stride) % (N + 1);
                if (1..N).contains(&plane) && area > 0. {
                    field(d, f)
                } else {
                    0.
                }
            })
            .collect()
    })
}

fn near(got: f64, want: f64) {
    assert!((got - want).abs() < 1e-11, "{got:e} vs {want:e}");
}

#[test]
fn uniform_acceleration_matches_the_ordinary_gravity_step() {
    let cut = bracket::geometry(N, 0.).unwrap();
    let mut standard = model(&cut, 1., G, Physics::default());
    let mut forced = Forced::new(model(&cut, 1., [0.; 3], Physics::default())).unwrap();
    let g = acceleration(&cut, |d, _| G[d]);
    let expected = standard.step(DT, |_| false).unwrap();
    let report = forced
        .step(DT, g.each_ref().map(Vec::as_slice), |_| false)
        .unwrap();
    assert_eq!(expected.dt, DT);
    assert_eq!(report.step.phase_masses, expected.phase_masses);
    for (d, axis) in AXES.into_iter().enumerate() {
        near(
            report.step.solid_load.unwrap().pressure.force_n[d],
            expected.solid_load.unwrap().pressure.force_n[d],
        );
        for (&u, &v) in standard
            .state()
            .velocity(axis)
            .iter()
            .zip(forced.state().velocity(axis))
        {
            near(u, v);
        }
    }
    for (&p, &q) in standard
        .state()
        .pressure()
        .unwrap()
        .iter()
        .zip(forced.state().pressure().unwrap())
    {
        near(p, q);
    }
}

#[test]
fn changing_accelerations_do_work_after_transport_viscosity_and_gravity() {
    let cut = bracket::geometry(N, 0.).unwrap();
    let physics = Physics {
        momentum_transport: MomentumTransport::Centered,
        ..Default::default()
    };
    let mut forced = Forced::new(model(&cut, 0., G, physics)).unwrap();
    let wet = cut.fluid_volumes();
    let mut time = 0.;
    for (k, dt) in [DT, DT / 2., DT].into_iter().enumerate() {
        let field = acceleration(&cut, |d, f| {
            ((f * (2 * k + 1) + 7 * d) % 13) as f64 / 8. - 0.5
        });
        let report = forced
            .step(dt, field.each_ref().map(Vec::as_slice), |_| false)
            .unwrap();
        assert_eq!(report.step.interval_start, time);
        assert_eq!(report.step.attempts, 1);
        assert_eq!(report.step.dt, dt);
        time += dt;
        let state = forced.state();
        assert_eq!(state.time(), time);
        assert_eq!(forced.last_report().unwrap().generation, k as u64 + 1);
        near(report.step.phase_masses[1], RHO * (1. - SOLID));
        if k > 0 {
            assert!(report.step.transport.volume_courant > 0.);
            assert!(report.step.viscosity.dissipation > 0.);
        }
        let p = state.pressure().unwrap();
        let mut work = 0.;
        let mut kinetic = 0.;
        for (d, axis) in AXES.into_iter().enumerate() {
            let stride = N.pow(d as u32);
            let mut impulse = 0.;
            for hi in 0..wet.len() {
                let q = [hi % N, hi / N % N, hi / (N * N)];
                let f = cut.geometry().face_index(axis, q).unwrap();
                if q[d] == 0 || cut.open_areas(axis)[f] == 0. {
                    continue;
                }
                let lo = hi - stride;
                let mass = RHO * (wet[lo] + wet[hi]) / 2.;
                let star = state.velocity(axis)[f] + dt * N as f64 * (p[hi] - p[lo]) / RHO;
                let dv = dt * field[d][f];
                impulse += mass * dv;
                work += mass * dv * (star - 0.5 * dv);
                let diffused = star - dv - dt * G[d];
                if k == 0 {
                    near(diffused, 0.);
                }
                kinetic += 0.5 * mass * diffused.powi(2);
            }
            near(report.impulse_ns[d], impulse);
            assert!(state.velocity(axis).iter().any(|v| v.abs() > 1e-5));
        }
        near(report.work_j, work);
        near(report.step.viscosity.kinetic_after, kinetic);
    }
}

fn assert_unchanged(actual: &Forced, control: &Forced) {
    assert_eq!(actual.state().generation(), control.state().generation());
    assert_eq!(actual.state().time(), control.state().time());
    assert_eq!(actual.state().pressure(), control.state().pressure());
    assert_eq!(
        actual.state().liquid_fraction(),
        control.state().liquid_fraction()
    );
    for axis in AXES {
        assert_eq!(
            actual.state().velocity(axis),
            control.state().velocity(axis)
        );
    }
    let last = |s: &Forced| {
        s.last_report()
            .map(|r| (r.time, r.dt, r.generation, r.solid_load))
    };
    assert_eq!(last(actual), last(control));
}

#[test]
fn failed_intervals_never_publish_or_retry_with_a_different_duration() {
    let cut = bracket::geometry(N, 0.).unwrap();
    let new = || Forced::new(model(&cut, 0., [0.; 3], Physics::default())).unwrap();
    let mut actual = new();
    let mut control = new();
    assert!(actual.last_report().is_none());
    // A closed loop in four uncut cells. Multiplying its strength preserves
    // zero divergence but violates the Courant bound at the requested dt.
    let ring = |magnitude: f64| {
        let mut fields = acceleration(&cut, |_, _| 0.);
        for (d, q, sign) in [
            (0, [2, 1, 1], 1.),
            (0, [2, 2, 1], -1.),
            (1, [1, 2, 1], -1.),
            (1, [2, 2, 1], 1.),
        ] {
            fields[d][cut.geometry().face_index(AXES[d], q).unwrap()] = magnitude * sign;
        }
        fields
    };
    let large = ring(65536.);
    assert!(matches!(
        actual.step(DT, large.each_ref().map(Vec::as_slice), |_| false),
        Err(Error::Courant { .. })
    ));
    assert_unchanged(&actual, &control);
    let field = ring(4.);
    let input = field.each_ref().map(Vec::as_slice);
    for sim in [&mut actual, &mut control] {
        sim.step(DT, input, |_| false).unwrap();
        near(
            sim.state().velocity(Axis::X)[cut.geometry().face_index(Axis::X, [2, 1, 1]).unwrap()],
            4. * DT,
        );
    }
    for stage in [Stage::BeforeTransport, Stage::Gravity, Stage::BeforeCommit] {
        assert_eq!(
            actual.step(DT, input, |s| s == stage).unwrap_err(),
            Error::Cancelled
        );
        assert_unchanged(&actual, &control);
    }
    let mut short = input;
    short[2] = &short[2][1..];
    assert_eq!(
        actual.step(DT, short, |_| false).unwrap_err(),
        Error::LengthMismatch
    );
    assert_eq!(
        actual.step(0., input, |_| false).unwrap_err(),
        Error::InvalidTimeStep
    );
    for (q, value, expected) in [
        ([0, 1, 1], 1., Error::InvalidSettings),
        ([4, 4, 6], 1., Error::InvalidSettings),
        ([2, 1, 1], f64::NAN, Error::ArithmeticFailure),
    ] {
        let mut invalid = field.clone();
        invalid[0][cut.geometry().face_index(Axis::X, q).unwrap()] = value;
        assert_eq!(
            actual
                .step(DT, invalid.each_ref().map(Vec::as_slice), |_| false)
                .unwrap_err(),
            expected
        );
        assert_unchanged(&actual, &control);
    }
    for sim in [&mut actual, &mut control] {
        sim.step(DT / 2., input, |_| false).unwrap();
    }
    assert_unchanged(&actual, &control);
}

#[test]
fn rejects_out_of_scope_simulations_before_accepting_forcing() {
    let cut = bracket::geometry(N, 0.).unwrap();
    let reject = |sim| assert!(matches!(Forced::new(sim), Err(Error::InvalidSettings)));
    let fresh = || model(&cut, 0., G, Physics::default());
    let mut advanced = fresh();
    advanced.step(DT, |_| false).unwrap();
    reject(advanced);
    reject(
        Simulation::new(
            cut.geometry().clone(),
            materials(),
            &vec![0.; N.pow(3)],
            config(G),
        )
        .unwrap(),
    );
    reject(model(&cut, 0.5, G, Physics::default()));
    let mut open = OpenBoundaries::default();
    open.0[0][0] = Some(OpenFace::Pressure {
        pressure_pa: 0.,
        inflow: Inflow {
            liquid_fraction: 0.,
            temperature_kelvin: 300.,
        },
    });
    let temperature = vec![300.; N.pow(3)];
    let thermal = ThermalInput {
        config: ThermalConfig {
            specific_heat_j_kg_k: [1.; 2],
            conductivity_w_m_k: [0.; 2],
            wall_temperature_kelvin: [[None; 2]; 3],
        },
        temperature_kelvin: &temperature,
    };
    for physics in [
        Physics {
            open_boundaries: open,
            ..Default::default()
        },
        Physics {
            periodic_axes: [false, true, false],
            ..Default::default()
        },
        Physics {
            momentum_transport: MomentumTransport::Incremental,
            ..Default::default()
        },
        Physics {
            constituents: VoxelConstituents::MiscibleLiquids {
                diffusivity_m2_s: 1e-4,
            },
            ..Default::default()
        },
        Physics {
            thermal: Some(thermal),
            ..Default::default()
        },
    ] {
        reject(model(&cut, 0., G, physics));
    }
    let mut strips = fresh();
    strips.enable_edge_wall_strips(4).unwrap();
    reject(strips);
}
