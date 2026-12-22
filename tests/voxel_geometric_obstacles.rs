//! Water/air interface regressions. Count native fractions before rendering.
//! The long tests use the original Surrogate Lab qualification geometries.
use rheon::{
    Axis, GridGeometry, PressureSettings, SolidMask,
    voxel_material::{
        GeometricTank, Inflow, MaterialPair, MaterialProperties, OpenFace, PressureBackend,
        VoxelMaterialConfig as Config, VoxelMaterialError as Error,
        VoxelMaterialPhysics as Physics, VoxelMaterialSimulation as Simulation,
        VoxelMaterialStage as Stage,
    },
};

const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];

fn config(gravity: [f64; 3]) -> Config {
    Config {
        pressure: PressureSettings {
            relative_residual: 1e-9,
            absolute_residual: 1e-14,
            divergence_limit: 1e-6,
            max_iterations: 1600,
        },
        memory_limit: 128 << 20,
        gravity,
    }
}

#[test]
fn water_slab_returns_after_a_reversal_across_the_periodic_seam() {
    check_reversal(GeometricTank::new, 0.18, 6 * 16);
}

#[test]
fn a_fully_discharging_slab_returns_without_mixed_cells() {
    check_reversal(GeometricTank::with_interface_substeps, 1e-10, 0);
}

fn check_reversal(
    build: fn(Simulation) -> Result<GeometricTank, Error>,
    error_limit: f64,
    mixed_limit: usize,
) {
    let grid = GridGeometry::at_cell_density([16, 4, 4], 8, [0.; 3]).unwrap();
    let water: Vec<_> = (0..grid.cell_len())
        .map(|i| f64::from(i % 16 >= 12))
        .collect();
    let sim = Simulation::new_with_periodic_axes(
        grid.clone(),
        MaterialPair::water_air(),
        &water,
        config([0.; 3]),
        [true, false, false],
    )
    .unwrap();
    let mut tank = build(sim).unwrap();
    let mut acceleration = AXES.map(|a| vec![0.; grid.face_len(a)]);
    // Symmetric triangular speed history. Both the continuous trajectory
    // and the beginning-of-step samples move four cells and return.
    let dt = 1. / 64.;
    for n in 0..64 {
        acceleration[0].fill(if (16..48).contains(&n) { -8. } else { 8. });
        let r = tank
            .step_forced(dt, acceleration.each_ref().map(Vec::as_slice), |_| false)
            .unwrap()
            .step;
        assert_eq!(r.dt, dt);
        assert!((r.transport.phase_volumes[0] - 0.125).abs() < 1e-13);
        assert!(r.transport.mass_courant <= 0.5 && r.transport.volume_courant <= 0.5);
        assert!(r.projection.actual_divergence_max < 1e-8);
        if n == 31 || n == 63 {
            let shift = if n == 31 { 4 } else { 0 };
            let f = tank.state().liquid_fraction();
            let error = f
                .iter()
                .enumerate()
                .map(|(i, v)| (v - water[(i + 16 - shift) % 16]).abs())
                .sum::<f64>()
                / 64.;
            let mixed = f.iter().filter(|&&v| v > 0.01 && v < 0.99).count();
            assert!(
                error < error_limit && mixed <= mixed_limit,
                "step {n}, error {error}, mixed {mixed}"
            );
            assert!(
                tank.state()
                    .velocity(Axis::X)
                    .iter()
                    .all(|u| u.abs() < 1e-10)
            );
        }
    }
}

#[test]
fn a_small_transverse_speed_survives_local_momentum_updates() {
    let grid = GridGeometry::new([4; 3], [0.125; 3], [0.; 3]).unwrap();
    let pair = MaterialPair::new(
        MaterialProperties::new(998.2, 0.).unwrap(),
        MaterialProperties::new(1.204, 0.).unwrap(),
    );
    let f = [0., 0.01, 1., 0.].repeat(16);
    let tiny = 1e-295;
    let sim = Simulation::new_with_periodic_axes(grid, pair, &f, config([1., tiny, 0.]), [true; 3])
        .unwrap();
    let mut tank = GeometricTank::with_interface_substeps(sim).unwrap();
    tank.step(0.125, |_| false).unwrap();
    let step = tank.step(0.125, |_| false).unwrap();
    assert_eq!(step.dt, 0.125);
    assert!(step.transport.momentum_substeps > 1);
    for u in tank.state().velocity(Axis::Y) {
        assert!((u / tiny - 0.25).abs() < 1e-12);
    }
}

#[test]
fn a_wall_film_can_leave_a_shelf_without_losing_water_on_retry() {
    let grid = GridGeometry::at_cell_density([5; 3], 25, [0.; 3]).unwrap();
    let mask = SolidMask::from_cells(&grid, [[1, 1, 1], [1, 1, 2], [2, 1, 1], [2, 1, 2]]).unwrap();
    let mut f = vec![0.; grid.cell_len()];
    f[grid.cell_index([1, 2, 1]).unwrap()] = 1.;
    let build = || {
        let mut physics = Physics::default();
        physics.open_boundaries.0[1][0] = Some(OpenFace::Pressure {
            pressure_pa: 0.,
            inflow: Inflow {
                liquid_fraction: 0.,
                temperature_kelvin: 293.15,
            },
        });
        let sim = Simulation::new_with_solid_mask(
            grid.clone(),
            MaterialPair::water_air(),
            &f,
            config([0., -9.81, 0.]),
            physics,
            PressureBackend::Multigrid,
            &mask,
        )
        .unwrap();
        GeometricTank::new(sim).unwrap()
    };
    let (mut run, mut control) = (build(), build());
    let mut drained = 0.;
    for tenth in 1..=5 {
        let target = f64::from(tenth) / 10.;
        while target - run.state().time() > 1e-13 {
            let speed = AXES
                .into_iter()
                .map(|a| {
                    run.state()
                        .velocity(a)
                        .iter()
                        .fold(0_f64, |m, v| m.max(v.abs()))
                })
                .sum::<f64>();
            let dt = (target - run.state().time())
                .min(0.02)
                .min(0.42 * grid.spacing()[0] / speed);
            if tenth == 4 {
                assert!(matches!(
                    run.step(dt / 2., |stage| stage == Stage::BeforeCommit),
                    Err(Error::Cancelled)
                ));
            }
            let report = run.step(dt, |_| false).unwrap();
            assert_eq!(report.dt, control.step(dt, |_| false).unwrap().dt);
            assert_eq!(
                run.state().liquid_fraction(),
                control.state().liquid_fraction()
            );
            let exchange = report.transport.open_exchange[1][0];
            drained += exchange.volume_out_m3[0] - exchange.volume_in_m3[0];
            let water = run.state().liquid_fraction().iter().sum::<f64>() * grid.cell_volume();
            assert!((water + drained - grid.cell_volume()).abs() < 1e-15);
            assert!(report.projection.actual_divergence_max < 1e-6);
        }
    }
    // The former one-sided reconstruction left over a quarter of
    // the original cell on the shelf at t=0.5 and did not clear it.
    assert!(drained > 0.85 * grid.cell_volume());
}

fn release(
    counts: [u64; 3],
    density: u32,
    scene: impl Fn(usize, usize, usize) -> (bool, bool),
) -> GeometricTank {
    let grid = GridGeometry::at_cell_density(counts, density, [0.; 3]).unwrap();
    let [nx, ny, _] = grid.counts();
    let mut solid = Vec::new();
    let mut initial = Vec::new();
    for id in 0..grid.cell_len() {
        let p = [id % nx, id / nx % ny, id / (nx * ny)];
        let (blocked, wet) = scene(p[0], p[1], p[2]);
        if blocked {
            solid.push(p);
        }
        initial.push(f64::from(wet && !blocked));
    }
    let open_cells = initial.len() - solid.len();
    let mask = SolidMask::from_cells(&grid, solid).unwrap();
    let sim = Simulation::new_with_solid_mask(
        grid.clone(),
        MaterialPair::water_air(),
        &initial,
        config([0., -9.81, 0.]),
        Physics::default(),
        PressureBackend::Multigrid,
        &mask,
    )
    .unwrap();
    let mut tank = GeometricTank::new(sim).unwrap();
    let volume = initial.iter().sum::<f64>() * grid.cell_volume();
    let h = grid.spacing()[0];
    for frame in 1..=70 {
        let target = f64::from(frame) / 10.;
        while target - tank.state().time() > 1e-13 {
            let speed = AXES
                .into_iter()
                .map(|a| {
                    tank.state()
                        .velocity(a)
                        .iter()
                        .fold(0_f64, |m, v| m.max(v.abs()))
                })
                .sum::<f64>();
            let mut dt = (target - tank.state().time())
                .min(0.02)
                .min(0.42 * h / speed);
            let report = loop {
                match tank.step(dt, |_| false) {
                    Ok(report) => break report,
                    Err(Error::Courant { .. } | Error::ViscousStability { .. }) if dt > 1e-8 => {
                        dt *= 0.5
                    }
                    Err(e) => panic!("time {}, {e}", tank.state().time()),
                }
            };
            assert!(report.transport.volume_courant <= 0.5 && report.transport.mass_courant <= 0.5);
            assert!(report.projection.actual_divergence_max <= 1e-6);
            assert!((report.transport.phase_volumes[0] - volume).abs() < 1e-11);
        }
        let f = tank.state().liquid_fraction();
        assert!(f.iter().all(|v| (0.0..=1.).contains(v)));
        for (i, &v) in f.iter().enumerate() {
            if mask.contains_cell([i % nx, i / nx % ny, i / (nx * ny)]) {
                assert_eq!(v, 0.);
            }
        }
    }
    let mixed = tank
        .state()
        .liquid_fraction()
        .iter()
        .filter(|&&f| f > 0.01 && f < 0.99)
        .count();
    let share = mixed as f64 / open_cells as f64;
    assert!(share < 0.15, "{share} mixed at 7 s");
    tank
}

#[test]
#[ignore = "seven physical seconds, run with --release --ignored"]
fn submerged_cup_retains_an_air_pocket() {
    let tank = release([18, 22, 18], 12, |i, j, k| {
        let r2 = (i as f64 - 8.5).powi(2) + (k as f64 - 8.5).powi(2);
        let cup = r2 < 36. && (11..=15).contains(&j) && (j == 15 || r2 >= 25.);
        let bubble = r2 + (j as f64 - 5.).powi(2) <= 3.7_f64.powi(2);
        (cup, j < 18 && !bubble)
    });
    let trapped = tank
        .state()
        .liquid_fraction()
        .iter()
        .enumerate()
        .filter(|&(id, &f)| {
            let r2 = ((id % 18) as f64 - 8.5).powi(2) + ((id / 396) as f64 - 8.5).powi(2);
            r2 < 25. && (11..15).contains(&(id / 18 % 22)) && f < 0.5
        })
        .count();
    assert!(trapped >= 40, "{trapped} air-majority cells in cup");
}

#[test]
#[ignore = "seven physical seconds, run with --release --ignored"]
fn water_flows_through_the_notches_and_remains_a_bulk_phase() {
    let tank = release([40, 18, 10], 8, |i, j, k| {
        let span = (1..9).contains(&k);
        let floor = match i {
            0..=11 => 10,
            12..=20 => 7,
            21..=29 => 4,
            _ => 1,
        };
        let edge = k == 1 || k == 8 || i == 1 || i == 38;
        let bed = (1..39).contains(&i) && (1..17).contains(&j) && (j <= floor || edge);
        let notch =
            j > floor && j <= floor + 2 && ((matches!(i, 11 | 29) && k < 6) || (i == 20 && k > 3));
        let water = (2..11).contains(&i) && (11..16).contains(&j);
        (span && (bed || notch), span && water)
    });
    let f = tank.state().liquid_fraction();
    assert!(f.iter().filter(|&&a| a >= 0.5).count() >= 200);
    assert!(
        f.iter()
            .enumerate()
            .any(|(i, &a)| i % 40 >= 30 && a >= 0.99)
    );
}

#[test]
fn tangential_motion_preserves_a_periodic_diagonal_band() {
    let grid = GridGeometry::new([16, 16, 4], [1.; 3], [0.; 3]).unwrap();
    // A periodic band bounded by i+j = 1 mod 16 and i+j = 9 mod 16
    // in physical cell-edge units. Tangential motion preserves the band.
    let water: Vec<_> = (0..grid.cell_len())
        .map(|i| match (i % 16 + i / 16 % 16) % 16 {
            0 | 8 => 0.5,
            1..=7 => 1.,
            _ => 0.,
        })
        .collect();
    let cfg = config([0.; 3]);
    let sim = Simulation::new_with_periodic_axes(
        grid.clone(),
        MaterialPair::water_air(),
        &water,
        cfg,
        [true; 3],
    )
    .unwrap();
    let mut tank = GeometricTank::new(sim).unwrap();
    let mut acceleration = AXES.map(|a| vec![0.; grid.face_len(a)]);
    acceleration[0].fill(0.125);
    acceleration[1].fill(-0.125);
    tank.step_forced(1., acceleration.each_ref().map(Vec::as_slice), |_| false)
        .unwrap();
    for _ in 0..32 {
        for (axis, speed) in AXES.into_iter().zip([0.125, -0.125, 0.]) {
            assert!(tank.state().velocity(axis).iter().all(|&v| v == speed));
        }
        let r = tank.step(1., |_| false).unwrap();
        assert_eq!(r.dt, 1.);
        assert!(r.transport.mass_courant <= 0.5 && r.transport.volume_courant <= 0.5);
        assert!((r.transport.phase_volumes[0] - 512.).abs() < 1e-10);
        assert_eq!(tank.state().liquid_fraction(), water);
    }
}
