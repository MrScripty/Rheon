use rheon::{
    Axis, GridGeometry, PressureSettings, SolidBox,
    voxel_material::{
        Inflow, MaterialPair, MaterialProperties, MomentumTransport, OpenBoundaries, OpenFace,
        ThermalConfig, ThermalInput, VoxelConstituents, VoxelMaterialConfig, VoxelMaterialError,
        VoxelMaterialPhysics, VoxelMaterialSimulation, VoxelMaterialStage,
    },
};
use std::f64::consts::TAU;

fn config(gravity: [f64; 3]) -> VoxelMaterialConfig {
    VoxelMaterialConfig {
        gravity,
        memory_limit: 32 << 20,
        pressure: PressureSettings {
            relative_residual: 1e-12,
            absolute_residual: 1e-13,
            divergence_limit: 1e-8,
            max_iterations: 2000,
        },
    }
}

fn two_liquids() -> MaterialPair {
    MaterialPair::new(
        MaterialProperties::new(2.0, 0.0).unwrap(),
        MaterialProperties::new(1.0, 0.0).unwrap(),
    )
}

#[test]
fn periodic_concentration_wave_converges_and_preserves_both_liquid_masses() {
    let diffusivity = 0.03;
    let duration = 0.08;
    let errors = [(8, 2), (16, 8), (32, 32), (64, 128)].map(|(n, steps)| {
        let grid = GridGeometry::new([n, 4, 4], [1.0 / n as f64, 0.25, 0.25], [0.0; 3]).unwrap();
        let wave = |x: usize| (TAU * (x as f64 + 0.5) / n as f64).cos();
        let initial = (0..grid.cell_len())
            .map(|i| 0.5 + 0.2 * wave(i % n as usize))
            .collect::<Vec<_>>();
        let mut sim = VoxelMaterialSimulation::new_with_physics(
            grid,
            two_liquids(),
            &initial,
            config([0.0; 3]),
            VoxelMaterialPhysics {
                periodic_axes: [true, false, false],
                constituents: VoxelConstituents::MiscibleLiquids {
                    diffusivity_m2_s: diffusivity,
                },
                ..Default::default()
            },
        )
        .unwrap();
        for _ in 0..steps {
            let report = sim.step(duration / f64::from(steps), |_| false).unwrap();
            assert!((report.phase_masses[0] - 1.0).abs() < 5e-15);
            assert!((report.phase_masses[1] - 0.5).abs() < 5e-15);
        }
        assert!((sim.state().time() - duration).abs() < 1e-15);
        let amplitude = 0.2 * (-diffusivity * TAU.powi(2) * duration).exp();
        sim.state()
            .liquid_fraction()
            .iter()
            .enumerate()
            .map(|(i, &actual)| (actual - (0.5 + amplitude * wave(i % n as usize))).abs())
            .fold(0.0, f64::max)
    });
    eprintln!("periodic miscible wave L-inf errors [8,16,32,64]: {errors:?}");
    assert!(
        errors[0] > 3.4 * errors[1] && errors[1] > 3.4 * errors[2],
        "{errors:?}"
    );
    assert!(errors[2] > 3.4 * errors[3] && errors[3] < 8e-6);
}

#[test]
fn reducing_the_timestep_converges_to_the_spatial_fourier_decay() {
    let n = 16;
    let diffusivity = 0.03;
    let end = 0.08;
    let grid = GridGeometry::new([n, 4, 4], [1.0 / n as f64, 0.25, 0.25], [0.0; 3]).unwrap();
    let wave = |i: usize| (TAU * (i as f64 + 0.5) / n as f64).cos();
    let initial = (0..grid.cell_len())
        .map(|i| 0.5 + 0.2 * wave(i % n as usize))
        .collect::<Vec<_>>();
    let eigenvalue =
        4.0 * diffusivity * (n as f64 * (std::f64::consts::PI / n as f64).sin()).powi(2);
    let expected = 0.5 + 0.2 * (-end * eigenvalue).exp() * wave(0);
    let errors = [8, 16, 32].map(|count| {
        let mut sim = VoxelMaterialSimulation::new_with_physics(
            grid.clone(),
            two_liquids(),
            &initial,
            config([0.0; 3]),
            VoxelMaterialPhysics {
                periodic_axes: [true, false, false],
                constituents: VoxelConstituents::MiscibleLiquids {
                    diffusivity_m2_s: diffusivity,
                },
                ..Default::default()
            },
        )
        .unwrap();
        for _ in 0..count {
            sim.step(end / f64::from(count), |_| false).unwrap();
        }
        assert!((sim.state().time() - end).abs() < 1e-15);
        (sim.state().liquid_fraction()[0] - expected).abs()
    });
    eprintln!("miscible temporal errors at 16 cells: {errors:?}");
    assert!(errors[0] > 1.95 * errors[1] && errors[1] > 1.95 * errors[2]);
}

#[test]
fn counterdiffusion_carries_sensible_energy_at_each_constituents_donor_temperature() {
    let grid = GridGeometry::new([4; 3], [0.25, 1.0, 1.0], [0.0; 3]).unwrap();
    let fractions = (0..grid.cell_len())
        .map(|i| f64::from(i % 4 == 0))
        .collect::<Vec<_>>();
    let temperature = (0..grid.cell_len())
        .map(|i| [330.0, 270.0, 280.0, 290.0][i % 4])
        .collect::<Vec<_>>();
    let mut sim = VoxelMaterialSimulation::new_with_physics(
        grid.clone(),
        two_liquids(),
        &fractions,
        config([0.0; 3]),
        VoxelMaterialPhysics {
            periodic_axes: [true, false, false],
            constituents: VoxelConstituents::MiscibleLiquids {
                diffusivity_m2_s: 0.01,
            },
            thermal: Some(ThermalInput {
                config: ThermalConfig {
                    specific_heat_j_kg_k: [3.0, 4.0],
                    conductivity_w_m_k: [0.0; 2],
                    wall_temperature_kelvin: [[None; 2]; 3],
                },
                temperature_kelvin: &temperature,
            }),
            ..Default::default()
        },
    )
    .unwrap();
    let before: f64 = fractions
        .iter()
        .zip(&temperature)
        .map(|(&f, &t)| (6.0 * f + 4.0 * (1.0 - f)) * grid.cell_volume() * t)
        .sum();
    let report = sim.step(0.625, |_| false).unwrap();
    let expected_fraction = [0.8, 0.1, 0.0, 0.1];
    let expected_temperature = [
        (0.8 * 6.0 * 330.0 + 0.1 * 4.0 * (270.0 + 290.0)) / 5.6,
        (0.9 * 4.0 * 270.0 + 0.1 * 6.0 * 330.0) / 4.2,
        280.0,
        (0.9 * 4.0 * 290.0 + 0.1 * 6.0 * 330.0) / 4.2,
    ];
    for (i, (&f, &t)) in sim
        .state()
        .liquid_fraction()
        .iter()
        .zip(sim.temperature_kelvin().unwrap())
        .enumerate()
    {
        assert!((f - expected_fraction[i % 4]).abs() < 1e-15);
        assert!((t - expected_temperature[i % 4]).abs() < 1e-12);
    }
    assert!((report.thermal.unwrap().sensible_energy_j - before).abs() < 2e-11);
}

#[test]
fn an_immersed_box_and_open_pressure_faces_have_zero_diffusive_normal_flux() {
    let grid = GridGeometry::new([4; 3], [0.25; 3], [0.0; 3]).unwrap();
    let solid = SolidBox::new(&grid, [1; 3], [3; 3]).unwrap();
    let fraction = (0..grid.cell_len())
        .map(|i| f64::from(i % 4 == 0))
        .collect::<Vec<_>>();
    let mut open = OpenBoundaries::default();
    open.0[0][0] = Some(OpenFace::Pressure {
        pressure_pa: 0.0,
        inflow: Inflow {
            liquid_fraction: 0.0,
            temperature_kelvin: 293.15,
        },
    });
    let mut sim = VoxelMaterialSimulation::new_with_physics(
        grid.clone(),
        two_liquids(),
        &fraction,
        config([0.0; 3]),
        VoxelMaterialPhysics {
            solid_box: Some(solid),
            open_boundaries: open,
            constituents: VoxelConstituents::MiscibleLiquids {
                diffusivity_m2_s: 0.01,
            },
            ..Default::default()
        },
    )
    .unwrap();
    let report = sim.step(1.0, |_| false).unwrap();
    assert_eq!(report.dt, sim.diffusion_timestep_limit().unwrap());
    let sample = |coord| sim.state().liquid_fraction()[grid.cell_index(coord).unwrap()];
    assert_eq!(sample([0, 1, 1]), 1.0);
    assert_eq!(sample([1, 1, 1]), 0.0);
    assert!((sample([0, 0, 0]) - (1.0 - report.dt * 0.16)).abs() < 1e-15);
    assert!(
        report
            .transport
            .open_exchange
            .into_iter()
            .flatten()
            .all(|face| { face.volume_in_m3 == [0.0; 2] && face.volume_out_m3 == [0.0; 2] })
    );
    let accepted = sim.state().liquid_fraction().to_vec();
    assert!(matches!(
        sim.step(1.0, |stage| stage == VoxelMaterialStage::BeforeCommit),
        Err(VoxelMaterialError::Cancelled)
    ));
    assert_eq!(sim.state().liquid_fraction(), accepted);
    assert_eq!(sim.state().time(), report.time);
}

#[test]
fn unequal_density_diffusion_and_advection_preserve_uniform_periodic_momentum_velocity() {
    for method in [
        MomentumTransport::DonorCell,
        MomentumTransport::LimitedLinear,
        MomentumTransport::Centered,
    ] {
        check_uniform_momentum_velocity(method);
    }
}

fn check_uniform_momentum_velocity(momentum_transport: MomentumTransport) {
    let grid = GridGeometry::new([4; 3], [0.25; 3], [0.0; 3]).unwrap();
    let fractions = (0..grid.cell_len())
        .map(|i| [0.0, 0.2, 0.75, 1.0][i % 4])
        .collect::<Vec<_>>();
    let mut sim = VoxelMaterialSimulation::new_with_physics(
        grid,
        two_liquids(),
        &fractions,
        config([0.5, -0.25, 0.125]),
        VoxelMaterialPhysics {
            periodic_axes: [true; 3],
            momentum_transport,
            constituents: VoxelConstituents::MiscibleLiquids {
                diffusivity_m2_s: 0.025,
            },
            ..Default::default()
        },
    )
    .unwrap();
    for _ in 0..8 {
        let report = sim.step(0.04, |_| false).unwrap();
        for (axis, acceleration) in [Axis::X, Axis::Y, Axis::Z]
            .into_iter()
            .zip([0.5, -0.25, 0.125])
        {
            assert!(
                sim.state()
                    .velocity(axis)
                    .iter()
                    .all(|&u| (u - acceleration * report.time).abs() < 2e-12),
                "{momentum_transport:?} {axis:?}"
            );
        }
    }
}

#[test]
fn constant_diffusivity_is_compared_to_two_measured_glycerol_profiles() {
    // Blue markers from Fig. 5a,b, doi:10.3390/photonics12090872.
    // Image axes calibrated from the plot ticks. Distances are measured from
    // the 25 wt% level in each frame, with approximately one pixel precision.
    let observations = [
        [
            (-9.94, 0.493),
            (-8.06, 0.473),
            (-6.0, 0.436),
            (-3.94, 0.384),
            (-2.06, 0.325),
            (2.06, 0.207),
            (3.94, 0.152),
            (6.0, 0.109),
            (8.06, 0.075),
            (9.94, 0.048),
            (12.0, 0.03),
            (14.06, 0.016),
        ],
        [
            (-10.0, 0.461),
            (-7.84, 0.436),
            (-6.08, 0.416),
            (-3.92, 0.343),
            (-1.96, 0.293),
            (1.96, 0.18),
            (3.92, 0.139),
            (6.08, 0.1),
            (8.04, 0.073),
            (10.0, 0.048),
            (11.96, 0.032),
            (13.92, 0.018),
        ],
    ];
    let [rho_glycerol, rho_water] = [1260.0, 998.0];
    let half_by_mass = rho_water / (rho_glycerol + rho_water);
    let x_cells = 64_usize;
    let grid = GridGeometry::new([x_cells as u64, 4, 4], [0.001, 0.005, 0.005], [0.0; 3]).unwrap();
    let initial = (0..grid.cell_len())
        .map(|i| {
            if i % x_cells < x_cells / 2 {
                half_by_mass
            } else {
                0.0
            }
        })
        .collect::<Vec<_>>();
    let mut sim = VoxelMaterialSimulation::new_with_physics(
        grid,
        MaterialPair::new(
            MaterialProperties::new(rho_glycerol, 0.0).unwrap(),
            MaterialProperties::new(rho_water, 0.0).unwrap(),
        ),
        &initial,
        config([0.0; 3]),
        VoxelMaterialPhysics {
            // D'Errico et al., independent Taylor-dispersion measurement at
            // infinite dilution and 25 C, doi:10.1021/je049917u.
            constituents: VoxelConstituents::MiscibleLiquids {
                diffusivity_m2_s: 1.025e-9,
            },
            ..Default::default()
        },
    )
    .unwrap();
    for (minutes, advance, samples) in [(214, 214, observations[0]), (270, 56, observations[1])] {
        for _ in 0..advance {
            assert_eq!(sim.step(60.0, |_| false).unwrap().dt, 60.0);
        }
        let calculated = sim.state().liquid_fraction()[..x_cells]
            .iter()
            .map(|&f| rho_glycerol * f / (rho_glycerol * f + rho_water * (1.0 - f)))
            .collect::<Vec<_>>();
        let mid = calculated
            .windows(2)
            .position(|w| w[0] >= 0.25 && w[1] < 0.25)
            .unwrap();
        let origin =
            mid as f64 + (calculated[mid] - 0.25) / (calculated[mid] - calculated[mid + 1]);
        let mut max_error = 0.0_f64;
        let mut squared_error = 0.0_f64;
        for (x_mm, measured) in samples {
            let x = origin + x_mm; // One cell per millimetre.
            let lo = x as usize;
            let computed = calculated[lo] + x.fract() * (calculated[lo + 1] - calculated[lo]);
            let error = (computed - measured).abs();
            max_error = max_error.max(error);
            squared_error += error * error;
        }
        let rmse = (squared_error / samples.len() as f64).sqrt();
        eprintln!(
            "glycerol after {minutes} min, aligned at 25 wt%: RMS {rmse:.5}, max {max_error:.5} in mass fraction"
        );
        assert!(rmse < 0.07 && max_error < 0.12);
    }
}
