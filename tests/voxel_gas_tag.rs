//! A gas-origin label rides the transported gas without altering the flow.
use rheon::{
    Axis, GridGeometry, PressureSettings, SolidMask,
    voxel_material::{
        GeometricTank, Inflow, MaterialPair, OpenFace, PressureBackend,
        VoxelMaterialConfig as Config, VoxelMaterialError as Error,
        VoxelMaterialPhysics as Physics, VoxelMaterialSimulation as Simulation,
        VoxelMaterialStage as Stage,
    },
};

const LIMIT: usize = 32 << 20;
const NO_TAG: [[f64; 2]; 3] = [[0.; 2]; 3];

#[test]
fn a_uniform_trace_survives_when_individual_face_contributions_underflow() {
    let grid = GridGeometry::new([8; 3], [0.5; 3], [0.; 3]).unwrap();
    let inflow = Inflow {
        liquid_fraction: 0.,
        temperature_kelvin: 293.15,
    };
    let mut physics = Physics::default();
    physics.open_boundaries.0[0] = [
        Some(OpenFace::VelocityInlet {
            speed_m_s: 0.25,
            inflow,
        }),
        Some(OpenFace::Pressure {
            pressure_pa: 0.,
            inflow,
        }),
    ];
    let sim = Simulation::new_with_physics(
        grid,
        MaterialPair::water_air(),
        &[0.; 512],
        Config {
            pressure: PressureSettings {
                relative_residual: 1e-10,
                absolute_residual: 1e-14,
                divergence_limit: 1e-7,
                max_iterations: 1600,
            },
            gravity: [0.; 3],
            memory_limit: LIMIT,
        },
        physics,
    )
    .unwrap();
    let mut tank = GeometricTank::new(sim).unwrap();
    let trace = f64::from_bits(1);
    let mut tags = NO_TAG;
    tags[0][0] = trace;
    tank.enable_gas_tag(&[trace; 512], tags).unwrap();
    // 64 m³ in the duct and exactly one m³ enters and leaves per step.
    for _ in 0..3 {
        assert_eq!(tank.step(0.25, |_| false).unwrap().dt, 0.25);
        assert!(
            tank.tagged_gas_fraction()
                .unwrap()
                .iter()
                .all(|&t| t == trace)
        );
        let report = tank.gas_tag_report().unwrap();
        assert_eq!(report.volume_m3, 64. * trace);
        assert_eq!(report.volume_in_m3[0][0], trace);
        assert_eq!(report.volume_out_m3[0][1], trace);
    }
}

fn tank(limit: usize) -> GeometricTank {
    GeometricTank::new(masked(limit)).unwrap()
}

fn masked(limit: usize) -> Simulation {
    let grid = GridGeometry::new([8; 3], [0.125; 3], [0.; 3]).unwrap();
    let mask = SolidMask::from_cells(&grid, [[4, 4, 3], [4, 4, 4]]).unwrap();
    let mut f: Vec<_> = (0..grid.cell_len())
        .map(|i| match i / 8 % 8 {
            0..=3 => 1.,
            4 => 0.75,
            _ => 0.,
        })
        .collect();
    for index in [[4, 4, 3], [4, 4, 4]] {
        f[grid.cell_index(index).unwrap()] = 0.;
    }
    f[grid.cell_index([2, 2, 2]).unwrap()] = 0.;
    f[grid.cell_index([3, 2, 2]).unwrap()] = 0.125;
    Simulation::new_with_solid_mask(
        grid,
        MaterialPair::water_air(),
        &f,
        Config {
            pressure: PressureSettings {
                relative_residual: 1e-10,
                absolute_residual: 1e-14,
                divergence_limit: 1e-7,
                max_iterations: 1600,
            },
            gravity: [0., -9.81, 0.],
            memory_limit: limit,
        },
        Physics {
            surface_tension_n_m: 0.072,
            ..Default::default()
        },
        PressureBackend::Multigrid,
        &mask,
    )
    .unwrap()
}

#[test]
fn local_momentum_accounts_for_the_face_masks_and_both_wall_histories() {
    let sim = masked(LIMIT);
    let extra = GeometricTank::interface_substeps_payload(sim.state()).unwrap();
    let planes = GeometricTank::additional_payload(sim.state()).unwrap();
    assert_eq!(extra - planes, 3 * 9 * size_of::<u64>());
    let required = sim.allocated_bytes() + extra;
    let limit = required - 1;
    assert_eq!(
        GeometricTank::with_interface_substeps(masked(limit)).err(),
        Some(Error::BufferLimit { required, limit })
    );
    let mut exact = GeometricTank::with_interface_substeps(masked(required)).unwrap();
    assert_eq!(exact.allocated_bytes(), required);
    exact.step(0.002, |_| false).unwrap();
    assert_eq!(exact.allocated_bytes(), required);
}

fn charge(tank: &GeometricTank) -> Vec<f64> {
    tank.state()
        .liquid_fraction()
        .iter()
        .enumerate()
        .map(|(i, f)| if i / 8 % 8 < 4 { 1. - f } else { 0. })
        .collect()
}

#[test]
fn admission_checks_available_gas_and_budgets_both_time_levels() {
    let mut run = tank(LIMIT);
    let initial = charge(&run);
    let original = run.allocated_bytes();
    assert_eq!(run.tagged_gas_fraction(), None);
    assert_eq!(run.gas_tag_report(), None);
    assert_eq!(
        run.enable_gas_tag(&initial[1..], NO_TAG),
        Err(Error::LengthMismatch)
    );
    let id = |p| run.state().geometry().cell_index(p).unwrap();
    for (cell, value) in [
        (id([4, 4, 4]), 0.125),
        (0, 0.125),
        (id([3, 2, 2]), 0.875_f64.next_up()),
        (id([2, 2, 2]), f64::NAN),
        (id([2, 2, 2]), -1e-90),
    ] {
        let mut invalid = initial.clone();
        invalid[cell] = value;
        assert_eq!(
            run.enable_gas_tag(&invalid, NO_TAG),
            Err(Error::InvalidFraction { cell })
        );
    }
    let mut invalid = NO_TAG;
    invalid[2][1] = 0.5;
    assert!(matches!(
        run.enable_gas_tag(&initial, invalid),
        Err(Error::InvalidOpenFace {
            axis: Axis::Z,
            high: true
        })
    ));
    assert_eq!(run.tagged_gas_fraction(), None);
    assert_eq!(run.allocated_bytes(), original);
    let extra = GeometricTank::gas_tag_payload(run.state()).unwrap();
    assert_eq!(extra, 2 * initial.len() * size_of::<f64>());
    let required = original + extra;
    let limit = required - 1;
    let mut small = tank(limit);
    assert_eq!(
        small.enable_gas_tag(&initial, NO_TAG),
        Err(Error::BufferLimit { required, limit })
    );
    assert_eq!(small.allocated_bytes(), original);
    assert_eq!(small.tagged_gas_fraction(), None);
    let mut exact = tank(required);
    exact.enable_gas_tag(&initial, NO_TAG).unwrap();
    assert_eq!(exact.allocated_bytes(), required);
    assert_eq!(
        exact.enable_gas_tag(&initial, NO_TAG),
        Err(Error::InvalidSettings)
    );
    assert_eq!(exact.tagged_gas_fraction().unwrap(), initial);
    assert_eq!(exact.gas_tag_report(), None);
    run.step(0.002, |_| false).unwrap();
    assert_eq!(
        run.enable_gas_tag(&initial, NO_TAG),
        Err(Error::InvalidSettings)
    );
}

#[test]
fn tracking_is_passive_and_only_publishes_with_the_accepted_step() {
    check_passive(|| tank(LIMIT));
    check_passive(|| GeometricTank::with_interface_substeps(masked(LIMIT)).unwrap());
}

fn check_passive(build: impl Fn() -> GeometricTank) {
    let (mut run, mut control, mut replay) = (build(), build(), build());
    let initial = charge(&run);
    let dv = run.state().geometry().cell_volume();
    let stock = 1.875 * dv;
    run.enable_gas_tag(&initial, NO_TAG).unwrap();
    replay.enable_gas_tag(&initial, NO_TAG).unwrap();
    let zero = [Axis::X, Axis::Y, Axis::Z].map(|a| vec![0.; run.state().geometry().face_len(a)]);
    for count in 0..24 {
        let before = run.tagged_gas_fraction().unwrap().to_vec();
        let report = run.gas_tag_report();
        assert!(matches!(
            run.step(0.003, |stage| stage == Stage::BeforeCommit),
            Err(Error::Cancelled)
        ));
        assert_eq!(run.state().generation(), count);
        assert_eq!(run.tagged_gas_fraction().unwrap(), before);
        assert_eq!(run.gas_tag_report(), report);
        let step = run.step(0.002, |_| false).unwrap();
        control.step(step.dt, |_| false).unwrap();
        replay
            .step_forced(step.dt, zero.each_ref().map(Vec::as_slice), |_| false)
            .unwrap();
        let tag = run.tagged_gas_fraction().unwrap();
        let report = run.gas_tag_report().unwrap();
        assert_eq!(tag, replay.tagged_gas_fraction().unwrap());
        assert_eq!(
            run.state().liquid_fraction(),
            control.state().liquid_fraction()
        );
        assert_eq!(run.state().pressure(), control.state().pressure());
        for a in [Axis::X, Axis::Y, Axis::Z] {
            assert_eq!(run.state().velocity(a), control.state().velocity(a));
        }
        assert!(tag.iter().enumerate().all(|(i, &t)| {
            if run.state().density(i).is_none() {
                t == 0.
            } else {
                (0.0..=1. - run.state().liquid_fraction()[i]).contains(&t)
            }
        }));
        assert_eq!(report.volume_in_m3, NO_TAG);
        assert_eq!(report.volume_out_m3, NO_TAG);
        assert!(report.balance_error_m3 <= report.budget_m3);
        assert!((report.volume_m3 - stock).abs() < 1e-14);
        assert!((tag.iter().sum::<f64>() * dv - stock).abs() < 1e-14);
    }
    assert!(
        run.tagged_gas_fraction()
            .unwrap()
            .iter()
            .zip(initial)
            .any(|(t, f)| (t - f).abs() > 0.01)
    );
}
