use rheon::{
    Axis, GridGeometry, PressureSettings, SolidBox,
    voxel_material::{
        MaterialPair, MaterialProperties, ThermalConfig, ThermalInput, VoxelMaterialConfig,
        VoxelMaterialPhysics, VoxelMaterialSimulation,
    },
};

fn config(gravity: [f64; 3]) -> VoxelMaterialConfig {
    VoxelMaterialConfig {
        pressure: PressureSettings {
            relative_residual: 1e-12,
            absolute_residual: 1e-13,
            divergence_limit: 1e-8,
            max_iterations: 4000,
        },
        gravity,
        memory_limit: 64 << 20,
    }
}

fn material_pair() -> MaterialPair {
    MaterialPair::new(
        MaterialProperties::new(4.0, 0.015).unwrap(),
        MaterialProperties::new(1.0, 0.006).unwrap(),
    )
}

fn setup() -> (GridGeometry, SolidBox, Vec<f64>) {
    let grid = GridGeometry::new([8; 3], [0.125; 3], [0.0; 3]).unwrap();
    let solid = SolidBox::new(&grid, [2, 2, 2], [6, 5, 5]).unwrap();
    let initial = (0..grid.cell_len())
        .map(|cell| f64::from(u8::from(cell / 8 % 8 < 4)))
        .collect();
    (grid, solid, initial)
}

fn assert_blocked(grid: &GridGeometry, solid: SolidBox, sim: &VoxelMaterialSimulation) {
    for axis in [Axis::X, Axis::Y, Axis::Z] {
        let [nx, ny, nz] = grid.face_counts(axis);
        for z in 0..nz {
            for y in 0..ny {
                for x in 0..nx {
                    let face = [x, y, z];
                    if solid.blocks_face(axis, face) {
                        assert_eq!(
                            sim.state().velocity(axis)[grid.face_index(axis, face).unwrap()],
                            0.0
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn fixed_box_displaces_both_phases_and_carries_the_archimedean_load() {
    let (grid, solid, initial) = setup();
    let mut sim = VoxelMaterialSimulation::new_with_physics(
        grid.clone(),
        material_pair(),
        &initial,
        config([0.0, -9.81, 0.0]),
        VoxelMaterialPhysics {
            solid_box: Some(solid),
            periodic_axes: [true, false, true],
            ..Default::default()
        },
    )
    .unwrap();
    let report = sim.step(0.01, |_| false).unwrap();
    let load = report.solid_load.unwrap();
    let displaced_liquid = 0.5 * 0.25 * 0.375;
    let displaced_gas = 0.5 * 0.125 * 0.375;
    let expected = 9.81 * (4.0 * displaced_liquid + displaced_gas);
    eprintln!(
        "stratified hydrostatic load {:?}, expected Y={expected:e} N",
        load.pressure
    );
    assert!((load.pressure.force_n[1] - expected).abs() < 1e-9);
    assert!(
        load.pressure.force_n[0]
            .abs()
            .max(load.pressure.force_n[2].abs())
            < 1e-9
    );
    assert!(load.pressure.torque_n_m.iter().all(|t| t.abs() < 1e-9));
    assert_eq!(
        report.phase_masses,
        [4.0 * (0.5 - displaced_liquid), 0.5 - displaced_gas]
    );
    assert!(
        [Axis::X, Axis::Y, Axis::Z]
            .into_iter()
            .flat_map(|a| sim.state().velocity(a))
            .all(|v| v.abs() < 1e-9)
    );
    assert_blocked(&grid, solid, &sim);
    assert!(
        sim.state()
            .density(grid.cell_index([2, 2, 2]).unwrap())
            .is_none()
    );
}

#[test]
fn fixed_box_couples_to_a_periodic_two_material_flow_with_heat() {
    let (grid, solid, initial) = setup();
    let temperatures = initial
        .iter()
        .map(|&f| 285.0 + 25.0 * f)
        .collect::<Vec<_>>();
    let mut sim = VoxelMaterialSimulation::new_with_physics(
        grid.clone(),
        material_pair(),
        &initial,
        config([2.0, 0.0, 0.0]),
        VoxelMaterialPhysics {
            solid_box: Some(solid),
            periodic_axes: [true, false, true],
            surface_tension_n_m: 0.072,
            thermal: Some(ThermalInput {
                config: ThermalConfig {
                    specific_heat_j_kg_k: [5.0, 2.0],
                    conductivity_w_m_k: [0.1, 0.01],
                    wall_temperature_kelvin: [[None; 2]; 3],
                },
                temperature_kelvin: &temperatures,
            }),
            ..Default::default()
        },
    )
    .unwrap();
    let first = sim.step(0.01, |_| false).unwrap();
    for _ in 0..19 {
        sim.step(0.01, |_| false).unwrap();
        assert_blocked(&grid, solid, &sim);
    }
    let last = sim.last_report().unwrap();
    let load = last.solid_load.unwrap();
    eprintln!("periodic channel load at {} s: {load:?}", last.time);
    assert!(load.pressure.force_n[0] > 0.0);
    assert!(load.viscosity.force_n[0] > 0.0);
    for (initial, now) in first.phase_masses.into_iter().zip(last.phase_masses) {
        assert!((initial - now).abs() < 1e-12);
    }
    let energy_drift =
        last.thermal.unwrap().sensible_energy_j - first.thermal.unwrap().sensible_energy_j;
    assert!(energy_drift.abs() < 1e-10);
    let inside = grid.cell_index([3, 3, 3]).unwrap();
    assert_eq!(sim.temperature_kelvin().unwrap()[inside], 0.0);
    assert_eq!(sim.state().liquid_fraction()[inside], 0.0);
}
