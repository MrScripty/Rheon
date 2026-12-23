use rheon::{
    Axis, GridGeometry, PressureSettings,
    voxel_material::{
        GeometricTank, MaterialPair, PressureBackend, VoxelMaterialConfig, VoxelMaterialError,
        VoxelMaterialPhysics, VoxelMaterialSimulation, VoxelMaterialStage, WallContactAngles,
    },
};

const WATER_AIR_TENSION: f64 = 0.072;
const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const RADIUS: f64 = 0.22;
const LIMIT: usize = 96 * 1024 * 1024;

fn config() -> VoxelMaterialConfig {
    VoxelMaterialConfig {
        pressure: PressureSettings {
            relative_residual: 1e-11,
            absolute_residual: 1e-11,
            divergence_limit: 1e-8,
            max_iterations: 8000,
        },
        gravity: [0.0; 3],
        memory_limit: LIMIT,
    }
}

fn grid(n: u64) -> GridGeometry {
    GridGeometry::new([n; 3], [1.0 / n as f64; 3], [0.0; 3]).unwrap()
}

fn coord(grid: &GridGeometry, i: usize) -> [usize; 3] {
    let [nx, ny, _] = grid.counts();
    [i % nx, i / nx % ny, i / (nx * ny)]
}

fn spherical_fraction(grid: &GridGeometry) -> Vec<f64> {
    sphere_at(grid, [0.5; 3])
}

fn sphere_at(grid: &GridGeometry, center: [f64; 3]) -> Vec<f64> {
    let h = grid.spacing()[0];
    let half_diagonal = h * 3.0_f64.sqrt() * 0.5;
    (0..grid.cell_len())
        .map(|i| {
            let xyz = grid.cell_position(coord(grid, i)).unwrap();
            let relative = std::array::from_fn::<_, 3, _>(|d| xyz[d] - center[d]);
            let distance = relative.iter().map(|v| v * v).sum::<f64>().sqrt();
            if distance + half_diagonal <= RADIUS {
                return 1.0;
            }
            if distance - half_diagonal >= RADIUS {
                return 0.0;
            }
            // Integrate cut cells independently of the solver using midpoint
            // quadrature. Fully interior and exterior cells were proved above.
            const SAMPLES: usize = 16;
            let offset = |i: usize| h * ((i as f64 + 0.5) / SAMPLES as f64 - 0.5);
            let mut inside = 0;
            for z in 0..SAMPLES {
                for y in 0..SAMPLES {
                    for x in 0..SAMPLES {
                        let r2: f64 = [x, y, z]
                            .into_iter()
                            .zip(relative)
                            .map(|(i, v)| (v + offset(i)).powi(2))
                            .sum();
                        inside += usize::from(r2 < RADIUS * RADIUS);
                    }
                }
            }
            inside as f64 / (SAMPLES * SAMPLES * SAMPLES) as f64
        })
        .collect()
}

#[test]
fn sessile_drops_reproduce_the_young_laplace_jump() {
    check_sessile_drops(PressureBackend::Cpu);
}

#[test]
#[ignore = "requires an NVIDIA CUDA device and the cuda Cargo feature"]
fn cuda_sessile_drops_reproduce_the_young_laplace_jump() {
    check_sessile_drops(PressureBackend::Cuda);
}

fn check_sessile_drops(backend: PressureBackend) {
    for angle in [60.0_f64, 90.0, 120.0] {
        for n in [24, 32] {
            let g = grid(n);
            let center = [0.5, -RADIUS * angle.to_radians().cos(), 0.5];
            let fractions = sphere_at(&g, center);
            let contacts = WallContactAngles([[None; 2], [Some(angle), None], [None; 2]]);
            let mut s = VoxelMaterialSimulation::new_with_pressure_backend(
                g.clone(),
                MaterialPair::water_air(),
                &fractions,
                config(),
                VoxelMaterialPhysics {
                    periodic_axes: [true, false, true],
                    surface_tension_n_m: WATER_AIR_TENSION,
                    wall_contact_angles: contacts,
                    ..Default::default()
                },
                backend,
            )
            .unwrap();
            let report = s.step(0.001, |_| false).unwrap();
            assert_eq!(s.pressure_backend(), backend);
            assert!(report.projection.pressure.iterations > 0);
            assert_eq!(s.state().liquid_fraction(), fractions);
            assert_eq!(s.wall_contact_angles(), contacts);
            assert!(report.projection.actual_divergence_max <= config().pressure.divergence_limit);
            let pressure = s.state().pressure().unwrap();
            let mut core = Vec::new();
            let mut exterior = Vec::new();
            for (i, &pressure) in pressure.iter().enumerate() {
                let p = g.cell_position(coord(&g, i)).unwrap();
                let radius = (0..3)
                    .map(|d| (p[d] - center[d]).powi(2))
                    .sum::<f64>()
                    .sqrt();
                if radius < RADIUS * 0.75 {
                    core.push(pressure);
                }
                if radius > RADIUS * 1.5 {
                    exterior.push(pressure);
                }
            }
            let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
            let jump = mean(&core) - mean(&exterior);
            let error = (jump / (2.0 * WATER_AIR_TENSION / RADIUS) - 1.0).abs();
            let speed = AXES
                .into_iter()
                .flat_map(|a| s.state().velocity(a))
                .map(|v| v.abs())
                .fold(0.0, f64::max);
            eprintln!(
                "{backend:?} sessile drop {angle}°, {n}³: jump {jump:.8} Pa, relative error {error:.8}, max face speed {speed:e} m/s"
            );
            assert!(error < if angle < 90.0 { 0.11 } else { 0.01 });
        }
    }
}

#[test]
fn invalid_wetting_is_rejected_before_stepping() {
    let g = grid(4);
    let fraction = vec![0.5; g.cell_len()];
    for (angle, periodic, tension) in [
        (90.0, true, WATER_AIR_TENSION),
        (90.0, false, 0.0),
        (0.0, false, WATER_AIR_TENSION),
        (180.0, false, WATER_AIR_TENSION),
        (f64::NAN, false, WATER_AIR_TENSION),
    ] {
        let result = VoxelMaterialSimulation::new_with_wetting(
            g.clone(),
            MaterialPair::water_air(),
            &fraction,
            config(),
            [periodic, false, false],
            tension,
            WallContactAngles([[None, Some(angle)], [None; 2], [None; 2]]),
        );
        assert!(matches!(
            result,
            Err(VoxelMaterialError::InvalidWallContactAngle {
                axis: Axis::X,
                high: true
            })
        ));
    }
}

#[test]
fn the_prescribed_angle_drives_spreading_or_retraction_at_each_wall_orientation() {
    let n = 16;
    let g = grid(n);
    for (d, axis) in AXES.into_iter().enumerate() {
        let periodic = std::array::from_fn(|a| a != d);
        for high in [false, true] {
            let mut center = [0.5; 3];
            center[d] = if high { 1.0 } else { 0.0 };
            let fractions = sphere_at(&g, center);
            let layer = if high { n as usize - 1 } else { 0 };
            let wall_fraction = |f: &[f64]| {
                f.iter()
                    .enumerate()
                    .filter(|(i, _)| coord(&g, *i)[d] == layer)
                    .map(|(_, v)| *v)
                    .sum::<f64>()
            };
            let initial = wall_fraction(&fractions);
            for angle in [60.0, 120.0] {
                let mut walls = WallContactAngles::default();
                walls.0[d][usize::from(high)] = Some(angle);
                let mut s = VoxelMaterialSimulation::new_with_wetting(
                    g.clone(),
                    MaterialPair::water_air(),
                    &fractions,
                    config(),
                    periodic,
                    WATER_AIR_TENSION,
                    walls,
                )
                .unwrap();
                let first = s.step(0.01, |_| false).unwrap();
                let next = s.step(0.01, |_| false).unwrap();
                let change = wall_fraction(s.state().liquid_fraction()) - initial;
                eprintln!(
                    "{axis:?} high={high} angle {angle}°: wall-layer fraction sum change {change:e}"
                );
                assert!((90.0_f64 - angle).signum() * change > 1e-5);
                for phase in 0..2 {
                    assert!(
                        (next.phase_masses[phase] / first.phase_masses[phase] - 1.0).abs() < 1e-12
                    );
                }
            }
        }
    }
}

#[test]
fn short_time_wall_layer_volume_converges_under_timestep_refinement() {
    let g = grid(16);
    let fractions = sphere_at(&g, [0.5, 0.0, 0.5]);
    let walls = WallContactAngles([[None; 2], [Some(60.0), None], [None; 2]]);
    let wall_volume_change = |steps| {
        let mut s = VoxelMaterialSimulation::new_with_wetting(
            g.clone(),
            MaterialPair::water_air(),
            &fractions,
            config(),
            [true, false, true],
            WATER_AIR_TENSION,
            walls,
        )
        .unwrap();
        let dt = 0.02 / f64::from(steps);
        for _ in 0..steps {
            assert_eq!(s.step(dt, |_| false).unwrap().dt, dt);
        }
        s.state()
            .liquid_fraction()
            .iter()
            .zip(&fractions)
            .enumerate()
            .filter(|(i, _)| coord(&g, *i)[1] == 0)
            .map(|(_, (end, start))| end - start)
            .sum::<f64>()
            * g.cell_volume()
    };
    let volumes = [2, 4, 8, 16].map(wall_volume_change);
    let deltas = [
        volumes[1] - volumes[0],
        volumes[2] - volumes[1],
        volumes[3] - volumes[2],
    ];
    eprintln!(
        "wetted wall layer volume changes {volumes:?} m³, successive differences {deltas:?} m³"
    );
    assert!(volumes[0] > 0.0);
    for (coarse, fine) in [(deltas[0], deltas[1]), (deltas[1], deltas[2])] {
        assert!((1.9..2.1).contains(&(coarse / fine)), "{volumes:?}");
    }
}

#[test]
fn young_laplace_pressure_jump_has_the_correct_sign_and_scale() {
    check_young_laplace_pressure_jump(PressureBackend::Cpu);
}

#[test]
#[ignore = "requires an NVIDIA CUDA device and the cuda Cargo feature"]
fn cuda_young_laplace_pressure_jump_has_the_correct_sign_and_scale() {
    check_young_laplace_pressure_jump(PressureBackend::Cuda);
}

#[test]
fn multigrid_recovers_the_young_laplace_pressure_jump() {
    check_young_laplace_pressure_jump(PressureBackend::Multigrid);
}

fn check_young_laplace_pressure_jump(backend: PressureBackend) {
    let expected = 2.0 * WATER_AIR_TENSION / RADIUS;
    let mut errors = Vec::new();
    for n in [16, 24, 32] {
        let g = grid(n);
        let fractions = spherical_fraction(&g);
        let mut s = VoxelMaterialSimulation::new_with_pressure_backend(
            g.clone(),
            MaterialPair::water_air(),
            &fractions,
            config(),
            VoxelMaterialPhysics {
                periodic_axes: [true; 3],
                surface_tension_n_m: WATER_AIR_TENSION,
                ..Default::default()
            },
            backend,
        )
        .unwrap();
        let r = s.step(0.001, |_| false).unwrap();
        assert_eq!(s.pressure_backend(), backend);
        assert!(r.projection.pressure.iterations > 0);
        assert!(r.projection.actual_divergence_max <= config().pressure.divergence_limit);
        assert_eq!(s.state().liquid_fraction(), fractions);
        let pressure = s.state().pressure().unwrap();
        let mut core = Vec::new();
        let mut exterior = Vec::new();
        for (i, &p) in pressure.iter().enumerate() {
            let xyz = g.cell_position(coord(&g, i)).unwrap();
            let radius = xyz.iter().map(|v| (v - 0.5).powi(2)).sum::<f64>().sqrt();
            if radius <= RADIUS * 0.5 {
                core.push(p);
            } else if radius >= RADIUS * 1.5 {
                exterior.push(p);
            }
        }
        assert!(!core.is_empty() && !exterior.is_empty());
        let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
        let jump = mean(&core) - mean(&exterior);
        let speed = AXES
            .iter()
            .map(|&a| {
                s.state()
                    .velocity(a)
                    .iter()
                    .map(|v| v.abs())
                    .fold(0.0, f64::max)
            })
            .fold(0.0, f64::max);
        let error = (jump / expected - 1.0).abs();
        eprintln!(
            "{backend:?} drop {n}³: pressure jump {jump:.8} Pa, relative error {error:.8}, max face speed {speed:e} m/s"
        );
        errors.push(error);
        assert!(jump > 0.0);
    }
    assert!(errors[2] < 0.10, "{errors:?}");
    assert!(errors[2] < errors[0], "{errors:?}");
}

#[test]
fn geometric_surface_tension_keeps_subnormal_water_without_a_spurious_failure() {
    let grid = grid(12);
    let mut water: Vec<_> = (0..grid.cell_len())
        .map(|i| f64::from(i % 12 < 3))
        .collect();
    let cell = grid.cell_index([8, 6, 6]).unwrap();
    // A trace below the representable range of a normal velocity update
    // can remain after a mixed cell has discharged almost all its water.
    for trace in [1e-304, f64::from_bits(1024)] {
        water[cell] = trace;
        let sim = VoxelMaterialSimulation::new_with_surface_tension(
            grid.clone(),
            MaterialPair::water_air(),
            &water,
            config(),
            [false; 3],
            WATER_AIR_TENSION,
        )
        .unwrap();
        let mut run = GeometricTank::with_interface_substeps(sim).unwrap();
        let step = run.step(1e-5, |_| false).unwrap();
        assert_eq!(run.state().liquid_fraction()[cell], trace);
        assert!((step.transport.phase_volumes[0] - 0.25).abs() < 1e-12);
        assert!(
            AXES.into_iter()
                .all(|a| run.state().velocity(a).iter().all(|&v| v == 0.))
        );
    }
}

#[test]
fn a_flat_interface_has_zero_capillary_acceleration_and_the_timestep_is_bounded() {
    let grid = grid(8);
    let fraction = (0..grid.cell_len())
        .map(|i| if i % 8 < 4 { 1.0 } else { 0.0 })
        .collect::<Vec<_>>();
    let pair = MaterialPair::water_air();
    let mut s = VoxelMaterialSimulation::new_with_surface_tension(
        grid,
        pair,
        &fraction,
        config(),
        [true, false, false],
        WATER_AIR_TENSION,
    )
    .unwrap();
    let limit = s.capillary_timestep_limit().unwrap();
    let rho = (pair.liquid().density() + pair.gas().density()) / 2.0;
    let expected =
        0.5 * (rho * 0.125_f64.powi(3) / (std::f64::consts::PI * WATER_AIR_TENSION)).sqrt();
    assert!((limit - expected).abs() < 5e-15);
    let r = s.step(2.0 * limit, |_| false).unwrap();
    assert_eq!(r.dt, limit);
    assert_eq!(r.attempts, 1);
    assert_eq!(s.state().liquid_fraction(), fraction);
    assert!(s.state().pressure().unwrap().iter().all(|&p| p == 0.0));
    for axis in AXES {
        assert!(s.state().velocity(axis).iter().all(|&u| u == 0.0));
    }
}

#[test]
fn cancellation_during_capillarity_preserves_the_accepted_state_and_phase_budgets() {
    let grid = grid(12);
    let fractions = spherical_fraction(&grid);
    let mut s = VoxelMaterialSimulation::new_with_surface_tension(
        grid,
        MaterialPair::water_air(),
        &fractions,
        config(),
        [true; 3],
        WATER_AIR_TENSION,
    )
    .unwrap();
    let first = s.step(0.001, |_| false).unwrap();
    let pressure = s.state().pressure().unwrap().to_vec();
    let velocities = AXES.map(|a| s.state().velocity(a).to_vec());
    let mut checkpoints = 0;
    let failed = s.step(0.001, |stage| {
        if stage == VoxelMaterialStage::SurfaceTension {
            checkpoints += 1;
        }
        checkpoints == 5
    });
    assert!(matches!(failed, Err(VoxelMaterialError::Cancelled)));
    assert_eq!(s.state().time(), first.time);
    assert_eq!(s.state().generation(), first.generation);
    assert_eq!(s.state().pressure().unwrap(), pressure);
    assert_eq!(s.state().liquid_fraction(), fractions);
    for (axis, velocity) in AXES.into_iter().zip(velocities) {
        assert_eq!(s.state().velocity(axis), velocity);
    }
    let second = s.step(0.001, |_| false).unwrap();
    assert!(
        s.state()
            .liquid_fraction()
            .iter()
            .zip(fractions)
            .any(|(&a, b)| a != b)
    );
    for (after, before) in second.phase_masses.into_iter().zip(first.phase_masses) {
        assert!((after - before).abs() < 1e-11 * before);
    }
}

#[test]
fn capillary_curvature_preserves_repeated_planes_at_neutral_slip_ends() {
    // An extruded circular interface has varying slope but no spanwise
    // curvature. Using different curvature stencils on the two ends can
    // drive spanwise velocity even though every input plane is identical.
    let n = 16;
    for span in 0..3 {
        let mut counts = [n; 3];
        counts[span] = 4;
        let g = GridGeometry::new(counts, [1. / n as f64; 3], [0.; 3]).unwrap();
        let [u, v] = [(span + 1) % 3, (span + 2) % 3];
        let fractions = (0..g.cell_len())
            .map(|id| {
                let p = g.cell_position(coord(&g, id)).unwrap();
                (0.5 + n as f64 * ((p[u] - 0.5).hypot(p[v] - 0.5) - 0.25)).clamp(0., 1.)
            })
            .collect::<Vec<_>>();
        let mut cfg = config();
        cfg.gravity[v] = -0.98;
        let sim = VoxelMaterialSimulation::new_with_surface_tension(
            g,
            MaterialPair::water_air(),
            &fractions,
            cfg,
            [false; 3],
            24.5,
        )
        .unwrap();
        let mut tank = GeometricTank::new(sim).unwrap();
        for _ in 0..4 {
            tank.step(0.002, |_| false).unwrap();
            assert!(tank.state().velocity(AXES[span]).iter().all(|&w| w == 0.));
        }
        assert_ne!(tank.state().liquid_fraction(), fractions);
    }
}

#[test]
fn geometric_capillary_limit_preserves_the_forcing_clock_and_accepted_state() {
    let grid = grid(8);
    let f = (0..grid.cell_len())
        .map(|i| f64::from(i % 8 < 4))
        .collect::<Vec<_>>();
    let field = AXES.map(|a| vec![0.; grid.face_len(a)]);
    let sim = VoxelMaterialSimulation::new_with_surface_tension(
        grid,
        MaterialPair::water_air(),
        &f,
        config(),
        [true; 3],
        WATER_AIR_TENSION,
    )
    .unwrap();
    let limit = sim.capillary_timestep_limit().unwrap();
    let mut tank = GeometricTank::new(sim).unwrap();
    assert_eq!(tank.capillary_timestep_limit(), Some(limit));
    let result = tank.step_forced(2. * limit, field.each_ref().map(Vec::as_slice), |_| false);
    assert!(matches!(
        result,
        Err(VoxelMaterialError::Courant {
            actual: 1.,
            limit: 0.5
        })
    ));
    assert_eq!(tank.state().generation(), 0);
    assert!(tank.last_report().is_none());
    let r = tank
        .step_forced(limit, field.each_ref().map(Vec::as_slice), |_| false)
        .unwrap();
    assert_eq!(r.step.dt, limit);
    assert_eq!(tank.step(2. * limit, |_| false).unwrap().dt, limit);
    assert_eq!(tank.state().liquid_fraction(), f);
    assert!(
        AXES.into_iter()
            .all(|a| tank.state().velocity(a).iter().all(|&v| v == 0.))
    );
}

#[test]
fn geometric_wetting_responds_to_angle_and_rolls_back_after_cancelled_curvature() {
    let g = grid(16);
    let fractions = sphere_at(&g, [0.5, 0., 0.5]);
    for (angle, direction) in [(60., 1.), (120., -1.)] {
        let build = || {
            let s = VoxelMaterialSimulation::new_with_wetting(
                g.clone(),
                MaterialPair::water_air(),
                &fractions,
                config(),
                [true, false, true],
                WATER_AIR_TENSION,
                WallContactAngles([[None; 2], [Some(angle), None], [None; 2]]),
            )
            .unwrap();
            GeometricTank::new(s).unwrap()
        };
        let mut tank = build();
        let mut control = build();
        let first = tank.step(0.01, |_| false).unwrap();
        control.step(0.01, |_| false).unwrap();
        let cancelled = tank.step(0.005, |stage| stage == VoxelMaterialStage::SurfaceTension);
        assert!(matches!(cancelled, Err(VoxelMaterialError::Cancelled)));
        assert_eq!(tank.state().time(), first.time);
        assert_eq!(tank.last_report().unwrap().generation, first.generation);
        let next = tank.step(0.01, |_| false).unwrap();
        control.step(0.01, |_| false).unwrap();
        let after = tank.state().liquid_fraction();
        assert_eq!(after, control.state().liquid_fraction());
        for a in AXES {
            assert_eq!(tank.state().velocity(a), control.state().velocity(a));
        }
        let change = after
            .iter()
            .zip(&fractions)
            .enumerate()
            .filter(|(i, _)| coord(&g, *i)[1] == 0)
            .map(|(_, (end, start))| end - start)
            .sum::<f64>()
            * g.cell_volume();
        eprintln!("angle={angle} wall-layer change={change:e}");
        assert!(change * direction > 0.);
        assert!((next.transport.phase_volumes[0] - first.transport.phase_volumes[0]).abs() < 1e-13);
    }
}

#[test]
fn capillary_wave_restores_a_displaced_interface_at_the_finite_depth_frequency() {
    wave_crossing(false);
}

#[test]
fn geometric_capillary_wave_restores_a_displaced_interface_at_the_finite_depth_frequency() {
    wave_crossing(true);
}

fn wave_crossing(geometric: bool) {
    use rheon::voxel_material::MaterialProperties;
    use std::f64::consts::{PI, TAU};

    let nx = 24;
    let nz = 4;
    let dx = 1.0 / nx as f64;
    let depth = 0.5;
    let amplitude = 0.008;
    let sigma = 1.0;
    let liquid_density = 1.2;
    let gas_density = 0.8;
    let pair = MaterialPair::new(
        MaterialProperties::new(liquid_density, 0.0).unwrap(),
        MaterialProperties::new(gas_density, 0.0).unwrap(),
    );
    let g = GridGeometry::new([nx as u64, nx as u64, nz as u64], [dx; 3], [0.0; 3]).unwrap();
    let fraction = (0..g.cell_len())
        .map(|i| {
            let [x, y, _] = coord(&g, i);
            let lower = y as f64 * dx;
            // Each lateral strip of the cell has an exact liquid height.
            (0..64)
                .map(|s| {
                    let x = (x as f64 + (s as f64 + 0.5) / 64.0) * dx;
                    let height = depth + amplitude * (TAU * x).cos();
                    ((height - lower) / dx).clamp(0.0, 1.0)
                })
                .sum::<f64>()
                / 64.0
        })
        .collect::<Vec<_>>();
    let mode = |fractions: &[f64]| {
        2.0 * dx * dx / nz as f64
            * fractions
                .iter()
                .enumerate()
                .map(|(i, f)| {
                    let x = (i % nx) as f64 + 0.5;
                    f * (TAU * x * dx).cos()
                })
                .sum::<f64>()
    };
    // Linear dispersion for two inviscid layers with rigid top and bottom.
    let inertia = (liquid_density + gas_density) / (TAU * depth).tanh();
    let omega = (sigma * TAU.powi(3) / inertia).sqrt();
    let expected_crossing = PI / (2.0 * omega);
    let sim = VoxelMaterialSimulation::new_with_surface_tension(
        g,
        pair,
        &fraction,
        config(),
        [true, false, true],
        sigma,
    )
    .unwrap();
    let dt = sim.capillary_timestep_limit().unwrap();
    let crossing =
        |sample: &mut dyn FnMut() -> (rheon::voxel_material::VoxelMaterialStepReport, f64)| {
            let mut previous = mode(&fraction);
            for _ in 0..(1.25 * expected_crossing / dt).ceil() as usize {
                let (report, current) = sample();
                assert!((report.transport.phase_volumes[0] - depth * nz as f64 * dx).abs() < 1e-12);
                if current <= 0.0 {
                    return report.interval_start + report.dt * previous / (previous - current);
                }
                previous = current;
            }
            panic!("capillary wave must return through equilibrium")
        };
    let observed = if geometric {
        let mut tank = GeometricTank::new(sim).unwrap();
        crossing(&mut || {
            (
                tank.step(dt, |_| false).unwrap(),
                mode(tank.state().liquid_fraction()),
            )
        })
    } else {
        let mut donor = sim;
        crossing(&mut || {
            (
                donor.step(dt, |_| false).unwrap(),
                mode(donor.state().liquid_fraction()),
            )
        })
    };
    let relative_error = (observed / expected_crossing - 1.0).abs();
    eprintln!(
        "geometric={geometric} first crossing {observed:.9} s, reference {expected_crossing:.9} s, relative error {relative_error:.6}"
    );
    assert!(relative_error < 0.15);
}
