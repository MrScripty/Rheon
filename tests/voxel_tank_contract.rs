//! Public checks for the physical operations used by the live tank examples.
use rheon::{
    Axis, GridGeometry, PressureSettings,
    voxel_material::{
        ForcedCutSimulation, GeometricTank, Inflow, MaterialPair, MaterialProperties, OpenFace,
        OscillatingInlet, PressureBackend, VoxelMaterialConfig as Config,
        VoxelMaterialError as Error, VoxelMaterialPhysics as Physics,
        VoxelMaterialSimulation as Simulation, VoxelMaterialStage as Stage,
    },
};
use std::f64::consts::{PI, TAU};

fn grid() -> GridGeometry {
    GridGeometry::new([8, 6, 4], [0.125; 3], [0.; 3]).unwrap()
}
fn config() -> Config {
    Config {
        gravity: [0.; 3],
        memory_limit: 8 << 20,
        pressure: PressureSettings {
            relative_residual: 1e-11,
            absolute_residual: 1e-14,
            divergence_limit: 1e-8,
            max_iterations: 1000,
        },
    }
}

fn block(lo: [usize; 3], hi: [usize; 3]) -> Result<Simulation, Error> {
    let mut c = config();
    c.gravity = [0., -1., 0.];
    let grid = grid();
    Simulation::new_with_floor_block(
        grid.clone(),
        MaterialPair::water_air(),
        &vec![1.; grid.cell_len()],
        c,
        PressureBackend::Multigrid,
        lo,
        hi,
    )
}

#[test]
fn only_wet_faces_load_the_attached_block() {
    let mut sim = block([3, 0, 1], [5, 2, 3]).unwrap();
    assert_eq!(
        sim.state().floor_block_bounds(),
        Some(([3, 0, 1], [5, 2, 3]))
    );
    let rho = sim.state().materials().liquid().density();
    let report = sim.step(0.01, |_| false).unwrap();
    let force = report.solid_load.unwrap().pressure.force_n;
    // Pressure is zero at y=h/2. The only wetted horizontal face at
    // y=2h has gauge pressure -1.5 rho h with area 4 h².
    assert!(force[0].abs().max(force[2].abs()) < 1e-8);
    assert!((force[1] - 1.5 * rho * 4. * 0.125_f64.powi(3)).abs() < 1e-8);
    assert_eq!(report.transport.phase_volumes, [184. / 512., 0.]);
    for axis in [Axis::X, Axis::Y, Axis::Z] {
        assert!(sim.state().velocity(axis).iter().all(|u| u.abs() < 1e-9));
    }
}

#[test]
fn block_requires_floor_attachment_and_clear_passages() {
    for (lo, hi) in [
        ([3, 1, 1], [5, 3, 3]),
        ([0, 0, 1], [3, 2, 3]),
        ([2, 0, 1], [3, 2, 4]),
        ([2, 0, 1], [3, 6, 2]),
        ([4, 0, 2], [2, 2, 3]),
    ] {
        assert!(matches!(
            block(lo, hi),
            Err(Error::IncompatibleSolidGeometry)
        ));
    }
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn a_floor_block_cannot_be_recorded_as_an_empty_tank() {
    use rheon::{
        SessionIdentity,
        recording::{RecordingError, voxel_material_run},
    };
    let sim = block([3, 0, 1], [5, 2, 3]).unwrap();
    let id = SessionIdentity {
        run_id: 1,
        source_revision: "floor-test".into(),
    };
    assert!(matches!(
        voxel_material_run(id, &sim, [1; 32], "floor test"),
        Err(RecordingError::Unsupported("floor block"))
    ));
}

fn duct(high: bool) -> Simulation {
    profiled_duct(high, &[1.; 192])
}

fn profiled_duct(high: bool, fractions: &[f64]) -> Simulation {
    let mut physics = Physics::default();
    let inflow = Inflow {
        liquid_fraction: 1.,
        temperature_kelvin: 293.,
    };
    let side = usize::from(high);
    physics.open_boundaries.0[0][side] = Some(OpenFace::VelocityInlet {
        speed_m_s: PI * 0.2,
        inflow,
    });
    physics.open_boundaries.0[0][1 - side] = Some(OpenFace::Pressure {
        pressure_pa: 0.,
        inflow,
    });
    let fluid = MaterialProperties::new(2., 0.).unwrap();
    Simulation::new_with_pressure_backend(
        grid(),
        MaterialPair::new(fluid, fluid),
        fractions,
        config(),
        physics,
        PressureBackend::Multigrid,
    )
    .unwrap()
}

#[test]
fn geometric_forcing_uses_the_same_integrated_inlet_as_an_ordinary_step() {
    let build = || {
        let mut sim = profiled_duct(false, &[0.; 192]);
        sim.enable_integrated_inlet_ramp(0.5).unwrap();
        GeometricTank::new(sim).unwrap()
    };
    let mut reference = build();
    let mut forced = build();
    let zero = [Axis::X, Axis::Y, Axis::Z].map(|a| vec![0.; grid().face_len(a)]);
    for _ in 0..3 {
        let expected = reference.step(0.05, |_| false).unwrap();
        let actual = forced
            .step_forced(expected.dt, zero.each_ref().map(Vec::as_slice), |_| false)
            .unwrap();
        assert!(expected.transport.phase_volumes[0] > 0.);
        assert_eq!(
            actual.step.transport.phase_volumes,
            expected.transport.phase_volumes
        );
        assert_eq!(
            forced.state().liquid_fraction(),
            reference.state().liquid_fraction()
        );
        assert_eq!(forced.last_report().unwrap().time, expected.time);
    }
}

#[test]
fn two_mixed_cells_share_the_swept_water_in_either_direction() {
    // Equal densities give an exact prescribed plug. The three
    // successive phase traces are 1, 1/2, 0 up to rounding.
    for high in [false, true] {
        let mut row = [1., 1., 0.75, 0.25, 0., 0., 0., 0.];
        if high {
            row.reverse();
        }
        let mut run =
            OscillatingInlet::with_limited_phase(profiled_duct(high, &row.repeat(24)), 1.).unwrap();
        let step = run.step(1. / 16., |_| false).unwrap();
        let shift = 0.1 * (1. - (TAU / 16.).cos()) / 0.125;
        for (cell, &f) in run.state().liquid_fraction().iter().enumerate() {
            let i = cell % 8;
            let j = if high { 7 - i } else { i };
            let expected = row[i] + if matches!(j, 2 | 3) { 0.5 * shift } else { 0. };
            assert!((f - expected).abs() < 1e-11, "{i}: {f} vs {expected}");
        }
        assert!(
            (step.transport.phase_volumes[0] - (3. + shift) * 0.125 * 0.75 * 0.5).abs() < 1e-12
        );
    }
}

#[test]
fn reversing_plug_integrates_swept_volume_on_both_sides_and_next_cycle() {
    let area = 0.75 * 0.5;
    for high in [true, false] {
        let mut run = OscillatingInlet::new(duct(high), 1.).unwrap();
        for interval in 0..36 {
            let step = run.step(1. / 32., |_| false).unwrap();
            assert_eq!(step.dt, 1. / 32.);
            let time = (interval + 1) as f64 / 32.;
            let displacement = 0.1 * ((TAU * (time - step.dt)).cos() - (TAU * time).cos());
            let expected_u = 0.2 * PI * (TAU * time).sin() * if high { -1. } else { 1. };
            assert!(
                run.state()
                    .velocity(Axis::X)
                    .iter()
                    .all(|u| (u - expected_u).abs() < 1e-8)
            );
            for (side, face) in step.transport.open_exchange[0].iter().enumerate() {
                let sign = if side == usize::from(high) { 1. } else { -1. };
                assert!(
                    (face.volume_in_m3[0] - face.volume_out_m3[0] - sign * area * displacement)
                        .abs()
                        < 1e-11
                );
            }
        }
    }
}

#[test]
fn cancelled_reversing_flow_retries_the_same_interval() {
    for period in [0., -1., f64::NAN, f64::INFINITY] {
        assert!(matches!(
            OscillatingInlet::new(duct(false), period),
            Err(Error::InvalidSettings)
        ));
    }
    let mut run = OscillatingInlet::new(duct(false), 1.).unwrap();
    assert!(matches!(
        run.step(0.025, |s| s == Stage::BeforeCommit),
        Err(Error::Cancelled)
    ));
    assert_eq!(run.state().generation(), 0);
    assert!(run.state().velocity(Axis::X).iter().all(|&v| v == 0.));
    let report = run.step(0.025, |_| false).unwrap();
    assert_eq!(report.interval_start, 0.);
    assert!(report.transport.open_exchange[0][0].volume_in_m3[0] > 0.);
}

#[test]
fn a_tank_source_uses_mass_on_both_sides_of_the_interface() {
    let g = grid();
    let pair = MaterialPair::water_air();
    let f = (0..g.cell_len())
        .map(|i| f64::from(i % 8 < 4))
        .collect::<Vec<_>>();
    let sim = Simulation::new(g.clone(), pair, &f, config()).unwrap();
    let mut tank = ForcedCutSimulation::new_tank(sim).unwrap();
    let mut a = [Axis::X, Axis::Y, Axis::Z].map(|axis| vec![0.; g.face_len(axis)]);
    a[0][0] = 1.;
    assert!(matches!(
        tank.step(0.01, a.each_ref().map(Vec::as_slice), |_| false),
        Err(Error::InvalidSettings)
    ));
    assert_eq!(tank.state().generation(), 0);
    a[0][0] = 0.;
    let index = g.face_index(Axis::X, [4, 3, 2]).unwrap();
    a[0][index] = 2.;
    let step = tank
        .step(0.01, a.each_ref().map(Vec::as_slice), |_| false)
        .unwrap();
    let mass = 0.5 * g.cell_volume() * (pair.liquid().density() + pair.gas().density());
    assert!((step.impulse_ns[0] - mass * 0.02).abs() < 1e-14);
    assert!((step.work_j - 0.5 * mass * 0.02_f64.powi(2)).abs() < 1e-14);
    assert_eq!(tank.state().liquid_fraction(), f);
    assert!(tank.state().velocity(Axis::X)[index] > 0.);
    assert!(step.step.projection.actual_divergence_max < 1e-8);
    assert!(ForcedCutSimulation::new_tank(duct(false)).is_err());
}

#[test]
fn geometric_tanks_admit_open_periodic_and_capillary_but_reject_started_states() {
    let f = [0.5; 192];
    let pair = MaterialPair::water_air();
    let mut old = Simulation::new(grid(), pair, &f, config()).unwrap();
    old.step(0.001, |_| false).unwrap();
    for sim in [
        duct(false),
        Simulation::new_with_periodic_axes(grid(), pair, &f, config(), [true, false, false])
            .unwrap(),
        Simulation::new_with_surface_tension(grid(), pair, &f, config(), [false; 3], 0.072)
            .unwrap(),
    ] {
        let mut tank = GeometricTank::new(sim).unwrap();
        assert!(tank.last_report().is_none());
        tank.step(0.001, |_| false).unwrap();
        assert!(tank.last_report().is_some());
    }
    assert!(matches!(
        GeometricTank::new(old),
        Err(Error::InvalidSettings)
    ));
}

#[test]
fn geometric_tank_cancellation_rebuilds_the_same_fluxes_on_retry() {
    let recipe = || {
        let g = grid();
        let f = (0..g.cell_len())
            .map(|i| {
                if i / 8 % 6 < 3 {
                    [1., 0.9, 0.2, 0., 0., 0., 0., 0.][i % 8]
                } else {
                    0.
                }
            })
            .collect::<Vec<_>>();
        let mut c = config();
        c.gravity = [0., -9.81, 0.];
        let sim = Simulation::new_with_floor_block(
            g,
            MaterialPair::water_air(),
            &f,
            c,
            PressureBackend::Multigrid,
            [4, 0, 1],
            [6, 2, 3],
        )
        .unwrap();
        GeometricTank::new(sim).unwrap()
    };
    let (mut run, mut control) = (recipe(), recipe());
    let dt = 0.01;
    let initial = run.step(dt, |_| false).unwrap();
    control.step(dt, |_| false).unwrap();
    assert!(matches!(
        run.step(dt, |s| s == Stage::BeforeCommit),
        Err(Error::Cancelled)
    ));
    assert_eq!(run.state().generation(), 1);
    assert_eq!(
        run.state().liquid_fraction(),
        control.state().liquid_fraction()
    );
    for _ in 0..8 {
        let report = run.step(dt, |_| false).unwrap();
        control.step(dt, |_| false).unwrap();
        assert!(
            (report.transport.phase_volumes[0] - initial.transport.phase_volumes[0]).abs() < 1e-14
        );
        assert!(report.projection.actual_divergence_max < 1e-8);
        assert_eq!(run.state().time(), control.state().time());
        assert_eq!(
            run.state().liquid_fraction(),
            control.state().liquid_fraction()
        );
        for axis in [Axis::X, Axis::Y, Axis::Z] {
            assert_eq!(run.state().velocity(axis), control.state().velocity(axis));
        }
    }
}

fn check_identical_slices(field: &[f64], shape: [usize; 3], normal: usize) {
    let stride: usize = shape[..normal].iter().product();
    for slab in field.chunks_exact(stride * shape[normal]) {
        assert_eq!(&slab[stride..], &slab[..slab.len() - stride]);
    }
}

#[test]
fn geometric_tanks_preserve_a_planar_front_until_spanwise_forcing() {
    let axes = [Axis::X, Axis::Y, Axis::Z];
    let g = grid();
    let shape = g.counts();
    for (normal, &axis) in axes.iter().enumerate() {
        let along = (normal + 1) % 3;
        let up = (normal + 2) % 3;
        let f: Vec<_> = (0..g.cell_len())
            .map(|i| {
                let xyz = [
                    i % shape[0],
                    (i / shape[0]) % shape[1],
                    i / (shape[0] * shape[1]),
                ];
                f64::from(xyz[along] < shape[along] / 2 && xyz[up] < shape[up] / 2)
            })
            .collect();
        for backend in [PressureBackend::Cpu, PressureBackend::Multigrid] {
            let mut c = config();
            c.gravity[up] = -9.81;
            let sim = Simulation::new_with_pressure_backend(
                g.clone(),
                MaterialPair::water_air(),
                &f,
                c,
                Physics::default(),
                backend,
            )
            .unwrap();
            let mut tank = GeometricTank::new(sim).unwrap();
            for _ in 0..6 {
                let report = tank.step(0.005, |_| false).unwrap();
                let state = tank.state();
                let pressure = state.pressure().unwrap();
                let fraction = state.liquid_fraction();
                let reference = if backend == PressureBackend::Cpu {
                    0
                } else {
                    let rho = |i: usize| state.density(i).unwrap();
                    (0..g.cell_len())
                        .min_by(|&i, &j| rho(i).total_cmp(&rho(j)))
                        .unwrap()
                };
                assert_eq!(pressure[reference], 0.);
                assert!(report.projection.actual_divergence_max < 1e-8);
                assert!(state.velocity(axis).iter().all(|&v| v == 0.));
                check_identical_slices(fraction, shape, normal);
                check_identical_slices(pressure, shape, normal);
                for component in axes {
                    check_identical_slices(
                        state.velocity(component),
                        g.face_counts(component),
                        normal,
                    );
                }
            }
            assert_ne!(tank.state().liquid_fraction(), f);
            let mut a = axes.map(|component| vec![0.; g.face_len(component)]);
            let face = g.face_index(axis, [1, 1, 1]).unwrap();
            a[normal][face] = 2.;
            tank.step_forced(0.005, a.each_ref().map(Vec::as_slice), |_| false)
                .unwrap();
            assert!(tank.state().velocity(axis)[face] > 0.001);
        }
    }
}
