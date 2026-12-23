use rheon::{
    GridGeometry, PressureSettings,
    voxel_material::{
        MaterialPair, MaterialProperties, ThermalConfig, ThermalInput, VoxelMaterialConfig,
        VoxelMaterialError, VoxelMaterialPhysics, VoxelMaterialSimulation, VoxelMaterialStage,
    },
};
use std::f64::consts::TAU;

const MAX_BYTES: usize = 32 * 1024 * 1024;
const INSULATED: [[Option<f64>; 2]; 3] = [[None; 2]; 3];

fn simulation(
    grid: GridGeometry,
    materials: MaterialPair,
    fraction: &[f64],
    temperature: &[f64],
    periodic_axes: [bool; 3],
    config: ThermalConfig,
    gravity: [f64; 3],
) -> VoxelMaterialSimulation {
    VoxelMaterialSimulation::new_with_physics(
        grid,
        materials,
        fraction,
        VoxelMaterialConfig {
            pressure: PressureSettings {
                relative_residual: 1e-11,
                absolute_residual: 1e-12,
                divergence_limit: 1e-8,
                max_iterations: 2000,
            },
            gravity,
            memory_limit: MAX_BYTES,
        },
        VoxelMaterialPhysics {
            periodic_axes,
            thermal: Some(ThermalInput {
                config,
                temperature_kelvin: temperature,
            }),
            ..Default::default()
        },
    )
    .unwrap()
}

fn material_pair() -> MaterialPair {
    MaterialPair::new(
        MaterialProperties::new(3.0, 0.0).unwrap(),
        MaterialProperties::new(1.0, 0.0).unwrap(),
    )
}

#[test]
fn periodic_heat_mode_refines_against_fourier_decay() {
    let mut errors = Vec::new();
    // Uniform pure liquid with diffusivity 1/2 m²/s and wavelength 1 m.
    for n in [8, 16, 32] {
        let dx = 1.0 / n as f64;
        let grid = GridGeometry::new([n, 4, 4], [dx, 0.25, 0.25], [0.0; 3]).unwrap();
        let count = grid.cell_len();
        let mode = (0..count)
            .map(|i| (TAU * (i as f64 % n as f64 + 0.5) * dx).cos())
            .collect::<Vec<_>>();
        let t0 = mode.iter().map(|v| 300.0 + 20.0 * v).collect::<Vec<_>>();
        let mut sim = simulation(
            grid,
            material_pair(),
            &vec![1.0; count],
            &t0,
            [true, false, false],
            ThermalConfig {
                specific_heat_j_kg_k: [2.0, 1.0],
                conductivity_w_m_k: [3.0, 0.5],
                wall_temperature_kelvin: INSULATED,
            },
            [0.0; 3],
        );
        let time = 0.025;
        let steps = (time / sim.thermal_timestep_limit().unwrap()).ceil() as u32 * 2;
        for _ in 0..steps {
            let r = sim
                .step(time / f64::from(steps), |_| false)
                .unwrap()
                .thermal
                .unwrap();
            assert_eq!(r.wall_heat_j, [[0.0; 2]; 3]);
            assert!((r.sensible_energy_j / 1800.0 - 1.0).abs() < 1e-13);
        }
        let expected = 20.0 * (-0.5 * TAU * TAU * time).exp();
        let amplitude = sim
            .temperature_kelvin()
            .unwrap()
            .iter()
            .zip(mode)
            .map(|(&t, w)| (t - 300.0) * w)
            .sum::<f64>()
            * 2.0
            / count as f64;
        let error = (amplitude / expected - 1.0).abs();
        eprintln!("periodic thermal mode n={n}: amplitude {amplitude:.10} K, error {error:.8}");
        errors.push(error);
    }
    assert!(errors[2] < 0.002);
    assert!(
        errors.windows(2).all(|pair| pair[0] / pair[1] > 2.5),
        "{errors:?}"
    );
}

#[test]
fn halving_the_heat_timestep_refines_toward_discrete_fourier_decay() {
    let grid = GridGeometry::new([8, 4, 4], [0.125, 0.25, 0.25], [0.0; 3]).unwrap();
    let n = grid.cell_len();
    let t0 = (0..n)
        .map(|i| 300.0 + 20.0 * (TAU * (i as f64 % 8.0 + 0.5) / 8.0).cos())
        .collect::<Vec<_>>();
    let elapsed = 0.025;
    // Analytical time evolution under the centered periodic spatial operator.
    let decay = 4.0 * 0.5 * (TAU / 16.0).sin().powi(2) / 0.125_f64.powi(2);
    let reference = 300.0 + (t0[0] - 300.0) * (-decay * elapsed).exp();
    let errors = [8, 16, 32].map(|steps| {
        let mut sim = simulation(
            grid.clone(),
            material_pair(),
            &vec![1.0; n],
            &t0,
            [true, false, false],
            ThermalConfig {
                specific_heat_j_kg_k: [2.0, 1.0],
                conductivity_w_m_k: [3.0, 0.5],
                wall_temperature_kelvin: INSULATED,
            },
            [0.0; 3],
        );
        let dt = elapsed / f64::from(steps);
        for _ in 0..steps {
            assert_eq!(sim.step(dt, |_| false).unwrap().dt, dt);
        }
        (sim.temperature_kelvin().unwrap()[0] - reference).abs()
    });
    eprintln!("thermal temporal refinement errors {errors:?} K at {elapsed} s");
    assert!(
        errors
            .windows(2)
            .all(|pair| (1.95..2.1).contains(&(pair[0] / pair[1])))
    );
}

#[test]
fn composite_slab_preserves_the_analytical_temperature_profile_and_ledgers() {
    let grid = GridGeometry::new([8, 4, 4], [0.125, 0.25, 0.25], [0.0; 3]).unwrap();
    let count = grid.cell_len();
    let fraction = (0..count)
        .map(|i| f64::from(u8::from(i % 8 < 4)))
        .collect::<Vec<_>>();
    // 40 K across two equal half-slabs with conductivities 4 and 1 W/m/K.
    // Resistance is 0.625 m² K/W, giving 64 W through the 1 m² cross section.
    let analytical = (0..count)
        .map(|i| {
            let x = (i as f64 % 8.0 + 0.5) * 0.125;
            320.0 - 64.0 * (x.min(0.5) / 4.0 + (x - 0.5).max(0.0))
        })
        .collect::<Vec<_>>();
    let mut sim = simulation(
        grid,
        material_pair(),
        &fraction,
        &analytical,
        [false, true, false],
        ThermalConfig {
            specific_heat_j_kg_k: [1.0, 2.0],
            conductivity_w_m_k: [4.0, 1.0],
            wall_temperature_kelvin: [[Some(320.0), Some(280.0)], [None; 2], [None; 2]],
        },
        [0.0; 3],
    );
    for _ in 0..3 {
        let step = sim.step(1.0, |_| false).unwrap();
        assert!(step.dt < 1.0);
        let thermal = step.thermal.unwrap();
        assert!((thermal.wall_heat_j[0][0] / step.dt - 64.0).abs() < 1e-10);
        assert!((thermal.wall_heat_j[0][1] / step.dt + 64.0).abs() < 1e-10);
        assert_eq!(thermal.wall_heat_j[1..], [[0.0; 2]; 2]);
        assert!(thermal.energy_residual_j.abs() < 1e-10);
    }
    let error = sim
        .temperature_kelvin()
        .unwrap()
        .iter()
        .zip(analytical)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f64::max);
    eprintln!("composite slab max temperature error {error:e} K at 64 W exchange per wall");
    assert!(error < 1e-10);
}

#[test]
fn donor_energy_wraps_with_both_phases_and_a_cancelled_candidate_stays_disposable() {
    let grid = GridGeometry::new([4; 3], [0.25; 3], [0.0; 3]).unwrap();
    let fraction = (0..64)
        .map(|i| f64::from(u8::from(i % 4 == 3)))
        .collect::<Vec<_>>();
    let t0 = (0..64)
        .map(|i| if fraction[i] == 1.0 { 330.0 } else { 280.0 })
        .collect::<Vec<_>>();
    let mut sim = simulation(
        grid,
        material_pair(),
        &fraction,
        &t0,
        [true, false, false],
        ThermalConfig {
            specific_heat_j_kg_k: [4.0, 1.0],
            conductivity_w_m_k: [0.0; 2],
            wall_temperature_kelvin: INSULATED,
        },
        [2.0, 0.0, 0.0],
    );
    let first = sim.step(0.125, |_| false).unwrap();
    assert!(sim.thermal_timestep_limit().is_none());
    let first_temp = sim.temperature_kelvin().unwrap().to_vec();
    assert!(matches!(
        sim.step(0.125, |stage| stage == VoxelMaterialStage::BeforeCommit),
        Err(VoxelMaterialError::Cancelled)
    ));
    assert_eq!(sim.temperature_kelvin().unwrap(), first_temp);
    assert_eq!(sim.state().liquid_fraction(), fraction);
    let second = sim.step(0.125, |_| false).unwrap();
    let wrapped_fraction = second.dt * 0.25 / 0.25;
    let expected = (12.0 * 330.0 * wrapped_fraction + 280.0 * (1.0 - wrapped_fraction))
        / (12.0 * wrapped_fraction + 1.0 - wrapped_fraction);
    let actual = sim.temperature_kelvin().unwrap()[0];
    eprintln!("mixed seam temperature {actual:.12} K vs {expected:.12} K");
    assert!((actual - expected).abs() < 1e-11);
    assert!((sim.state().liquid_fraction()[0] - wrapped_fraction).abs() < 1e-12);
    assert!(
        (first.thermal.unwrap().sensible_energy_j - second.thermal.unwrap().sensible_energy_j)
            .abs()
            < 1e-11
    );
}
