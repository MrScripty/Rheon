use rheon::{
    Axis, GridGeometry, PressureSettings,
    voxel_material::{
        Inflow, MaterialPair, MaterialProperties, OpenBoundaries, OpenFace, ThermalConfig,
        ThermalInput, VoxelMaterialConfig, VoxelMaterialPhysics, VoxelMaterialSimulation,
    },
};

const GAS: Inflow = Inflow {
    liquid_fraction: 0.0,
    temperature_kelvin: 280.0,
};

fn config() -> VoxelMaterialConfig {
    VoxelMaterialConfig {
        pressure: PressureSettings {
            relative_residual: 1e-12,
            absolute_residual: 1e-13,
            divergence_limit: 1e-8,
            max_iterations: 2000,
        },
        gravity: [0.0; 3],
        memory_limit: 64 << 20,
    }
}

fn pair() -> MaterialPair {
    let material = MaterialProperties::new(2.0, 0.001).unwrap();
    MaterialPair::new(material, material)
}

#[test]
fn inlet_and_pressure_outlet_match_the_plug_flow_donor_oracle_on_each_axis() {
    check_thermal_plug(false);
}

#[test]
fn integrated_ramp_carries_phase_and_heat_through_the_same_swept_volume() {
    check_thermal_plug(true);
}

fn check_thermal_plug(integrated: bool) {
    let inlet = Inflow {
        liquid_fraction: 0.75,
        temperature_kelvin: 320.0,
    };
    let thermal = ThermalConfig {
        specific_heat_j_kg_k: [4.0, 1.0],
        conductivity_w_m_k: [0.0; 2],
        wall_temperature_kelvin: [[None; 2]; 3],
    };
    let grid = GridGeometry::new([8; 3], [0.125; 3], [0.0; 3]).unwrap();
    let target = 0.25;
    let dt = 0.1;
    let duration = 3.5 * dt;
    // Integrate the profile analytically. The fourth interval crosses
    // the end of the ramp. A unit inlet area makes distance equal volume.
    let distance = |t: f64| {
        if t >= duration {
            target * (t - 0.5 * duration)
        } else {
            let x = t / duration;
            target * duration * (x.powi(3) - 0.5 * x.powi(4))
        }
    };
    let inlet_capacity = 8.0 * inlet.liquid_fraction + 2.0 * (1.0 - inlet.liquid_fraction);
    let inlet_energy = inlet_capacity * inlet.temperature_kelvin;
    for (d, axis) in [Axis::X, Axis::Y, Axis::Z].into_iter().enumerate() {
        for reverse in [false, true] {
            let entry = usize::from(reverse);
            let exit = 1 - entry;
            let mut faces = OpenBoundaries::default();
            faces.0[d][entry] = Some(OpenFace::VelocityInlet {
                speed_m_s: target,
                inflow: inlet,
            });
            faces.0[d][exit] = Some(OpenFace::Pressure {
                pressure_pa: 7.0,
                inflow: GAS,
            });
            let mut periodic = [false; 3];
            periodic[(d + 1) % 3] = true;
            let mut sim = VoxelMaterialSimulation::new_with_physics(
                grid.clone(),
                pair(),
                &vec![0.0; grid.cell_len()],
                config(),
                VoxelMaterialPhysics {
                    open_boundaries: faces,
                    periodic_axes: periodic,
                    thermal: Some(ThermalInput {
                        config: thermal,
                        temperature_kelvin: &vec![280.0; grid.cell_len()],
                    }),
                    ..Default::default()
                },
            )
            .unwrap();
            assert!(sim.state().pressure().is_none());
            if integrated {
                sim.enable_integrated_inlet_ramp(duration).unwrap();
            }
            let sign = if reverse { -1. } else { 1. };
            let signed = if integrated { 0. } else { sign * target };
            assert!(
                sim.state()
                    .velocity(axis)
                    .iter()
                    .all(|&v| (v - signed).abs() < 1e-10)
            );
            let mut f = [0.0; 8];
            let mut e = [560.0; 8];
            for n in 0..12 {
                let speed = if integrated {
                    (distance((n + 1) as f64 * dt) - distance(n as f64 * dt)) / dt
                } else {
                    target
                };
                let signed = sign * speed;
                let courant = speed * dt / 0.125;
                let report = sim.step(dt, |_| false).unwrap();
                assert_eq!(report.dt, dt);
                let entry_budget = report.transport.open_exchange[d][entry];
                let exit_budget = report.transport.open_exchange[d][exit];
                // Both face areas are exactly 1 m².
                assert!(
                    (entry_budget.volume_in_m3[0] - speed * dt * inlet.liquid_fraction).abs()
                        < 1e-12
                );
                assert!((exit_budget.volume_out_m3[0] - speed * dt * f[7]).abs() < 1e-11);
                assert!(
                    (entry_budget.momentum_in_kg_m_s[d] - 2.0 * speed * dt * signed).abs() < 1e-12
                );
                assert!(
                    (exit_budget.momentum_out_kg_m_s[d] - 2.0 * speed * dt * signed).abs() < 1e-11
                );
                let heat = report.thermal.unwrap();
                assert!(
                    (heat.open_heat[d][entry].incoming_j - speed * dt * inlet_energy).abs() < 1e-10
                );
                assert!((heat.open_heat[d][exit].outgoing_j - speed * dt * e[7]).abs() < 1e-8);
                for j in (0..8).rev() {
                    let donor_f = if j == 0 {
                        inlet.liquid_fraction
                    } else {
                        f[j - 1]
                    };
                    let donor_e = if j == 0 { inlet_energy } else { e[j - 1] };
                    f[j] += courant * (donor_f - f[j]);
                    e[j] += courant * (donor_e - e[j]);
                }
            }
            let mut f_error = 0.0_f64;
            let mut t_error = 0.0_f64;
            for i in 0..grid.cell_len() {
                let coord = [i % 8, i / 8 % 8, i / 64];
                let j = if reverse { 7 - coord[d] } else { coord[d] };
                let expected_temperature = e[j] / (8.0 * f[j] + 2.0 * (1.0 - f[j]));
                f_error = f_error.max((sim.state().liquid_fraction()[i] - f[j]).abs());
                t_error = t_error
                    .max((sim.temperature_kelvin().unwrap()[i] - expected_temperature).abs());
            }
            assert!(
                sim.state()
                    .pressure()
                    .unwrap()
                    .iter()
                    .all(|p| (p - 7.0).abs() < 1e-8)
            );
            eprintln!(
                "plug {axis:?}, reverse {reverse}: fraction error {f_error:e}, temperature error {t_error:e} K"
            );
            assert!(f_error < 1e-10 && t_error < 1e-8);
        }
    }
}

#[test]
fn imposed_pressure_difference_accelerates_and_backflow_uses_the_reservoir() {
    let grid = GridGeometry::new([8, 4, 4], [0.125, 0.25, 0.25], [0.0; 3]).unwrap();
    let mut boundaries = OpenBoundaries::default();
    boundaries.0[0] = [
        Some(OpenFace::Pressure {
            pressure_pa: 0.0,
            inflow: GAS,
        }),
        Some(OpenFace::Pressure {
            pressure_pa: 2.0,
            inflow: Inflow {
                liquid_fraction: 1.0,
                ..GAS
            },
        }),
    ];
    let mut sim = VoxelMaterialSimulation::new_with_physics(
        grid.clone(),
        pair(),
        &vec![0.0; grid.cell_len()],
        config(),
        VoxelMaterialPhysics {
            open_boundaries: boundaries,
            ..Default::default()
        },
    )
    .unwrap();
    let dt = 0.02;
    sim.step(dt, |_| false).unwrap();
    assert!(
        sim.state()
            .velocity(Axis::X)
            .iter()
            .all(|&u| (u + dt).abs() < 1e-11)
    );
    for (cell, &p) in sim.state().pressure().unwrap().iter().enumerate() {
        let expected = 2.0 * (cell as f64 % 8.0 + 0.5) / 8.0;
        assert!((p - expected).abs() < 1e-10);
    }
    let report = sim.step(dt, |_| false).unwrap();
    assert!((report.transport.open_exchange[0][1].volume_in_m3[0] - dt * dt).abs() < 1e-12);
    assert!((report.phase_masses[0] - 2.0 * dt * dt).abs() < 1e-12);
}

#[test]
fn fully_open_pressure_box_balances_volume_with_an_immersed_solid() {
    let grid = GridGeometry::new([8; 3], [0.125; 3], [0.0; 3]).unwrap();
    let solid = rheon::SolidBox::new(&grid, [2; 3], [5; 3]).unwrap();
    let mut boundaries = OpenBoundaries(
        [[Some(OpenFace::Pressure {
            pressure_pa: 0.0,
            inflow: GAS,
        }); 2]; 3],
    );
    boundaries.0[2][1] = Some(OpenFace::Pressure {
        pressure_pa: 2.0,
        inflow: Inflow {
            liquid_fraction: 1.0,
            ..GAS
        },
    });
    let mut sim = VoxelMaterialSimulation::new_with_physics(
        grid.clone(),
        pair(),
        &vec![0.0; grid.cell_len()],
        config(),
        VoxelMaterialPhysics {
            open_boundaries: boundaries,
            solid_box: Some(solid),
            ..Default::default()
        },
    )
    .unwrap();
    let mut net_liquid = 0.0;
    let mut max_net_volume = 0.0_f64;
    for _ in 0..10 {
        let r = sim.step(0.02, |_| false).unwrap();
        let mut net = [0.0; 2];
        for face in r.transport.open_exchange.into_iter().flatten() {
            for (phase, change) in net.iter_mut().enumerate() {
                *change += face.volume_in_m3[phase] - face.volume_out_m3[phase];
            }
        }
        net_liquid += net[0];
        max_net_volume = max_net_volume.max((net[0] + net[1]).abs());
        assert!((r.transport.phase_volumes[0] - net_liquid).abs() < 1e-12);
    }
    let r = sim.last_report().unwrap();
    assert!(r.transport.open_exchange[2][1].volume_in_m3[0] > 0.0);
    assert!(r.transport.open_exchange[0][0].volume_out_m3[1] > 0.0);
    assert!(r.solid_load.is_some());
    eprintln!(
        "fully open box maximum net volume defect {max_net_volume:e} m³, cumulative liquid volume {net_liquid:e} m³"
    );
    assert!(max_net_volume < 1e-12);
}
