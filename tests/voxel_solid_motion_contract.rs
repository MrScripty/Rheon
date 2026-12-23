use rheon::{
    Axis, GridGeometry, PressureSettings, SolidBox,
    voxel_material::{
        MaterialPair, MaterialProperties, NoSlipWalls, PressureBackend, SolidMotion,
        VoxelMaterialConfig, VoxelMaterialError, VoxelMaterialPhysics, VoxelMaterialSimulation,
        VoxelMaterialStage,
    },
};

const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];

fn setup(gravity: [f64; 3], motion: SolidMotion) -> VoxelMaterialSimulation {
    setup_with_walls(
        gravity,
        motion,
        NoSlipWalls::default(),
        PressureBackend::Cpu,
    )
}

fn setup_with_walls(
    gravity: [f64; 3],
    motion: SolidMotion,
    no_slip_walls: NoSlipWalls,
    backend: PressureBackend,
) -> VoxelMaterialSimulation {
    let grid = GridGeometry::new([8; 3], [0.125; 3], [0.0; 3]).unwrap();
    let solid = SolidBox::new(&grid, [2, 2, 3], [5, 5, 5]).unwrap();
    let fractions = (0..grid.cell_len())
        .map(|i| if i / 8 % 8 < 4 { 1.0 } else { 0.0 })
        .collect::<Vec<_>>();
    VoxelMaterialSimulation::new_with_pressure_backend(
        grid,
        MaterialPair::new(
            MaterialProperties::new(2.0, 0.02).unwrap(),
            MaterialProperties::new(0.7, 0.01).unwrap(),
        ),
        &fractions,
        VoxelMaterialConfig {
            pressure: PressureSettings {
                relative_residual: 1e-12,
                absolute_residual: 1e-13,
                divergence_limit: 1e-8,
                max_iterations: 2000,
            },
            memory_limit: 32 << 20,
            gravity,
        },
        VoxelMaterialPhysics {
            periodic_axes: [true, false, true],
            solid_box: Some(solid),
            solid_motion: motion,
            no_slip_walls,
            ..Default::default()
        },
        backend,
    )
    .unwrap()
}

#[test]
fn laboratory_wall_reaction_is_external_to_the_translating_body_and_fluid() {
    let body_mass = 3.0;
    let driver = 4.0;
    let gravity = 0.8;
    let mut sim = setup_with_walls(
        [gravity, 0.0, 0.0],
        SolidMotion::FreeTranslation {
            axes: [true, false, false],
            mass_kg: body_mass,
            initial_velocity_m_s: [0.2, 0.0, 0.0],
            applied_force_n: [driver, 0.0, 0.0],
        },
        NoSlipWalls([[false; 2], [true; 2], [false; 2]]),
        PressureBackend::Cpu,
    );
    let state = sim.state();
    let grid = state.geometry();
    let fluid_mass = grid.cell_volume()
        * (0..grid.cell_len())
            .filter_map(|i| state.density(i))
            .sum::<f64>();
    let mut expected = world_momentum(&sim, body_mass)[0];
    let mut reaction_impulse = 0.0;
    for _ in 0..8 {
        let report = sim.step(0.01, |_| false).unwrap();
        let load: f64 = report.viscosity.domain_wall_force_n[1]
            .iter()
            .map(|force| force[0])
            .sum();
        reaction_impulse += report.dt * load;
        expected += report.dt * (driver + (body_mass + fluid_mass) * gravity - load);
        assert!((world_momentum(&sim, body_mass)[0] - expected).abs() < 1e-10);
        assert!(
            report
                .translation
                .unwrap()
                .combined_momentum_residual_kg_m_s[0]
                .abs()
                < 1e-10
        );
    }
    assert!(reaction_impulse.abs() > 1e-6);
}

fn world_momentum(sim: &VoxelMaterialSimulation, body_mass: f64) -> [f64; 3] {
    let state = sim.state();
    let frame = state.solid_frame().unwrap();
    let g = state.geometry();
    let mut p = frame.velocity_m_s.map(|v| body_mass * v);
    // Independent cell-centered calculation using the two bounding MAC
    // faces, including a fixed solid wall's zero relative normal trace.
    for i in 0..g.cell_len() {
        let Some(density) = state.density(i) else {
            continue;
        };
        let lo = [i % 8, i / 8 % 8, i / 64];
        for (d, axis) in AXES.into_iter().enumerate() {
            let mut hi = lo;
            hi[d] += 1;
            let w = 0.5
                * (state.velocity(axis)[g.face_index(axis, lo).unwrap()]
                    + state.velocity(axis)[g.face_index(axis, hi).unwrap()]);
            p[d] += g.cell_volume() * density * (w + frame.velocity_m_s[d]);
        }
    }
    p
}

#[test]
fn prescribed_acceleration_matches_the_inertial_force_and_analytic_trajectory() {
    let a = [0.75, 0.0, -0.5];
    let g = [0.0, -4.0, 0.0];
    let mut moving = setup(
        g,
        SolidMotion::Prescribed {
            initial_velocity_m_s: [0.0; 3],
            acceleration_m_s2: a,
        },
    );
    let mut equivalent = setup([-a[0], g[1], -a[2]], SolidMotion::Fixed);
    for _ in 0..12 {
        let report = moving.step(0.01, |_| false).unwrap();
        let fixed = equivalent.step(0.01, |_| false).unwrap();
        let pose = moving.state().solid_frame().unwrap();
        for (d, axis) in AXES.into_iter().enumerate() {
            assert!((pose.translation_m[d] - 0.5 * a[d] * report.time.powi(2)).abs() < 1e-15);
            assert!((pose.velocity_m_s[d] - a[d] * report.time).abs() < 1e-15);
            assert!(
                moving
                    .state()
                    .velocity(axis)
                    .iter()
                    .zip(equivalent.state().velocity(axis))
                    .all(|(u, v)| (u - v).abs() < 1e-10)
            );
            let load = report.solid_load.unwrap();
            let reference = fixed.solid_load.unwrap();
            assert!((load.pressure.force_n[d] - reference.pressure.force_n[d]).abs() < 1e-10);
            assert!(
                (load.center_m[d] - reference.center_m[d] - pose.translation_m[d]).abs() < 1e-15
            );
        }
        assert_eq!(report.phase_masses, fixed.phase_masses);
    }
}

#[test]
fn a_free_box_and_fluid_share_the_applied_impulse_on_both_translation_axes() {
    check_free_box_and_fluid_impulse(PressureBackend::Cpu);
}

#[test]
#[ignore = "requires an NVIDIA CUDA device and the cuda Cargo feature"]
fn cuda_free_box_and_fluid_share_the_applied_impulse_on_both_translation_axes() {
    check_free_box_and_fluid_impulse(PressureBackend::Cuda);
}

#[test]
fn multigrid_free_box_and_fluid_share_the_applied_impulse() {
    check_free_box_and_fluid_impulse(PressureBackend::Multigrid);
}

fn check_free_box_and_fluid_impulse(backend: PressureBackend) {
    let force = [0.3, 0.0, -0.2];
    let body_mass = 0.18;
    let mut sim = setup_with_walls(
        [0.0; 3],
        SolidMotion::FreeTranslation {
            axes: [true, false, true],
            mass_kg: body_mass,
            initial_velocity_m_s: [0.0; 3],
            applied_force_n: force,
        },
        NoSlipWalls::default(),
        backend,
    );
    assert_eq!(sim.pressure_backend(), backend);
    let mut max_defect = 0.0_f64;
    for step in 0..10 {
        let report = sim.step(0.01, |_| false).unwrap();
        assert!(report.projection.pressure.iterations > 0);
        let momentum = world_momentum(&sim, body_mass);
        let transfer = report.translation.unwrap();
        assert!(transfer.fluid_impulse_on_solid_n_s[0] < 0.0);
        assert!(transfer.fluid_impulse_on_solid_n_s[2] > 0.0);
        if step == 0 {
            verify_first_pressure_impulse(&sim, &report);
        }
        for (d, actual) in momentum.into_iter().enumerate() {
            if d != 1 {
                let error = (actual - force[d] * report.time).abs();
                max_defect = max_defect.max(error);
                assert!(
                    error < 1e-10,
                    "axis {d}, t={}, defect {error:e}",
                    report.time
                );
            }
        }
    }
    let t = sim.state().time();
    let pose = sim.state().solid_frame().unwrap();
    eprintln!(
        "{backend:?} forced translation at {t} s: {pose:?}, max total momentum defect {max_defect:e} kg m/s"
    );
    assert!(pose.velocity_m_s[0] > 0.0 && pose.velocity_m_s[0] < force[0] * t / body_mass);
    assert!(pose.velocity_m_s[2] < 0.0 && pose.velocity_m_s[2] > force[2] * t / body_mass);
    assert!(matches!(
        sim.step(0.01, |stage| stage == VoxelMaterialStage::BeforeCommit),
        Err(VoxelMaterialError::Cancelled)
    ));
    assert_eq!(sim.state().solid_frame(), Some(pose));
    assert_eq!(sim.state().time(), t);
}

fn verify_first_pressure_impulse(
    sim: &VoxelMaterialSimulation,
    report: &rheon::voxel_material::VoxelMaterialStepReport,
) {
    let state = sim.state();
    let g = state.geometry();
    let solid = state.solid_box().unwrap();
    let (lo, hi) = solid.bounds();
    let pressure = state.pressure().unwrap();
    let speed = state.solid_frame().unwrap().velocity_m_s;
    let reaction = report.translation.unwrap().fluid_impulse_on_solid_n_s;
    // With the first interval starting at rest, there is no advective or
    // viscous impulse. Sum adjacent pressure cells and the wall-half-cell
    // inertial impulse directly, without using the motion solver's face masses.
    for (d, transverse) in [(0, [1, 2]), (2, [0, 1])] {
        let [a, b] = transverse;
        let mut defect = -reaction[d];
        for i in lo[a]..hi[a] {
            for j in lo[b]..hi[b] {
                let mut adjacent = [0; 3];
                adjacent[a] = i;
                adjacent[b] = j;
                for (normal, sign) in [(lo[d] - 1, 1.0), (hi[d], -1.0)] {
                    adjacent[d] = normal;
                    let cell = g.cell_index(adjacent).unwrap();
                    let mass = 0.5 * g.cell_volume() * state.density(cell).unwrap();
                    let area = g.cell_volume() / g.spacing()[d];
                    defect += sign * area * pressure[cell] * report.dt - speed[d] * mass;
                }
            }
        }
        assert!(
            defect.abs() < 1e-10,
            "axis {d}, pressure impulse defect {defect:e}"
        );
    }
}
