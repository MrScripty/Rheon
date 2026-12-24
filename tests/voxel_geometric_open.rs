//! Geometric phase transport through openings and across periodic seams.
use rheon::{
    Axis, GridGeometry, PressureSettings, SolidMask,
    voxel_material::{
        GeometricTank, Inflow, MaterialPair, OpenFace, OscillatingInlet, PressureBackend,
        VoxelMaterialConfig as Config, VoxelMaterialPhysics as Physics,
        VoxelMaterialSimulation as Simulation,
    },
};

const H: f64 = 0.125;
const SPEED: f64 = 0.25;
const DT: f64 = 0.0625;
const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];

fn config() -> Config {
    Config {
        pressure: PressureSettings {
            relative_residual: 1e-12,
            absolute_residual: 1e-14,
            divergence_limit: 1e-8,
            max_iterations: 1600,
        },
        memory_limit: 64 << 20,
        gravity: [0.; 3],
    }
}

fn duct(axis: usize, entry: usize, liquid_fraction: f64) -> Physics<'static> {
    let mut physics = Physics::default();
    let inflow = Inflow {
        liquid_fraction,
        temperature_kelvin: 293.15,
    };
    physics.open_boundaries.0[axis][entry] = Some(OpenFace::VelocityInlet {
        speed_m_s: SPEED,
        inflow,
    });
    physics.open_boundaries.0[axis][1 - entry] = Some(OpenFace::Pressure {
        pressure_pa: 1.,
        inflow: Inflow {
            liquid_fraction: 0.,
            ..inflow
        },
    });
    physics
}

#[test]
fn plug_flow_uses_the_reservoir_on_entry_and_the_outgoing_phase_slab_on_exit() {
    let grid = GridGeometry::new([8; 3], [H; 3], [0.; 3]).unwrap();
    let pair = MaterialPair::water_air();
    let initial = [1., 1., 0.75, 0., 0., 0., 0., 0.5];
    // Each cell exports 1/8 of a voxel. At x=3 the exported slab is
    // all gas. At the pressure opening the exported slab is all water.
    let expected = [0.96875, 1., 0.875, 0., 0., 0., 0., 0.375];
    for (d, axis) in AXES.into_iter().enumerate() {
        for entry in 0..2 {
            let station = |i: usize| {
                let x = (i / [1, 8, 64][d]) % 8;
                if entry == 0 { x } else { 7 - x }
            };
            let f: Vec<_> = (0..grid.cell_len()).map(|i| initial[station(i)]).collect();
            let mut physics = duct(d, entry, 0.75);
            physics.periodic_axes[(d + 1) % 3] = true;
            let sim =
                Simulation::new_with_physics(grid.clone(), pair, &f, config(), physics).unwrap();
            let mut tank = GeometricTank::new(sim).unwrap();
            let step = tank.step(DT, |_| false).unwrap();
            assert_eq!(step.dt, DT);
            let report = step.transport;
            let inlet = report.open_exchange[d][entry];
            let outlet = report.open_exchange[d][1 - entry];
            let volume = SPEED * DT; // Unit cross section.
            let signed = if entry == 0 { SPEED } else { -SPEED };
            let rho = 0.75 * pair.liquid().density() + 0.25 * pair.gas().density();
            assert!((inlet.volume_in_m3[0] - volume * 0.75).abs() < 1e-12);
            assert!((inlet.volume_in_m3[1] - volume * 0.25).abs() < 1e-12);
            assert!((outlet.volume_out_m3[0] - volume).abs() < 1e-12);
            assert!(outlet.volume_out_m3[1] < 1e-12);
            assert!((inlet.momentum_in_kg_m_s[d] - volume * rho * signed).abs() < 1e-10);
            assert!(
                (outlet.momentum_out_kg_m_s[d] - volume * pair.liquid().density() * signed).abs()
                    < 1e-10
            );
            for (i, &value) in tank.state().liquid_fraction().iter().enumerate() {
                assert!(
                    (value - expected[station(i)]).abs() < 1e-10,
                    "{d} {entry} {i}: {value}"
                );
            }
            assert!(
                tank.state()
                    .velocity(axis)
                    .iter()
                    .all(|&v| (v - signed).abs() < 1e-9)
            );
        }
    }
}

#[test]
fn periodic_slab_crosses_the_seam_in_both_directions_with_less_spreading_than_donor() {
    let grid = GridGeometry::new([16, 4, 4], [H; 3], [0.; 3]).unwrap();
    let initial: Vec<_> = (0..grid.cell_len())
        .map(|i| f64::from((6..10).contains(&(i % 16))))
        .collect();
    let water = 64. * grid.cell_volume();
    for acceleration in [-2., 2.] {
        let make = || {
            Simulation::new_with_periodic_axes(
                grid.clone(),
                MaterialPair::water_air(),
                &initial,
                Config {
                    gravity: [acceleration, 0., 0.],
                    ..config()
                },
                [true, false, false],
            )
            .unwrap()
        };
        let mut geometric = GeometricTank::new(make()).unwrap();
        let mut donor = make();
        let steps = 80;
        let dt = 1. / steps as f64;
        for _ in 0..steps {
            let report = geometric.step(dt, |_| false).unwrap();
            assert_eq!(report.dt, dt);
            assert_eq!(donor.step(dt, |_| false).unwrap().dt, dt);
            assert!((report.transport.phase_volumes[0] - water).abs() < 1e-13);
            assert!((report.transport.phase_volumes[1] - 3. * water).abs() < 1e-13);
            let u = geometric.state().velocity(Axis::X);
            for line in u.as_chunks::<17>().0 {
                assert_eq!(line[0], line[16]);
            }
        }
        // Integrate the speed at the start of each transport interval.
        // Periodic cell averages are exact overlaps with this translated slab.
        let shift = acceleration * dt * dt * (steps * (steps - 1) / 2) as f64 / H;
        let error = |f: &[f64]| {
            f.iter()
                .enumerate()
                .map(|(i, value)| {
                    let x = (i % 16) as f64 - shift;
                    let exact: f64 = [-16., 0., 16.]
                        .into_iter()
                        .map(|offset| ((x + 1.).min(10. + offset) - x.max(6. + offset)).max(0.))
                        .sum();
                    (value - exact).abs()
                })
                .sum::<f64>()
                / 64.
        };
        let sharp = error(geometric.state().liquid_fraction());
        let spread = error(donor.state().liquid_fraction());
        assert!(sharp < 0.2 * spread, "{acceleration} {sharp} vs {spread}");
        assert!(
            geometric
                .state()
                .velocity(Axis::X)
                .iter()
                .all(|&u| (u - acceleration).abs() < 1e-9)
        );
    }
}

#[test]
fn liquid_film_can_leave_through_a_pressure_opening() {
    check_exit_film(false);
    check_exit_film(true);
}

fn check_exit_film(substeps: bool) {
    let grid = GridGeometry::new([8, 4, 4], [H; 3], [0.; 3]).unwrap();
    let layer = 16. * grid.cell_volume();
    let pair = MaterialPair::water_air();
    for entry in 0..2 {
        let exit = 1 - entry;
        for film in [0.5, 0.05, 0.01, 0.003, 0.001, 0.0001] {
            let f: Vec<_> = (0..grid.cell_len())
                .map(|i| if i % 8 == 7 * exit { film } else { 0. })
                .collect();
            let sim = Simulation::new_with_physics(
                grid.clone(),
                MaterialPair::water_air(),
                &f,
                config(),
                duct(0, entry, 0.),
            )
            .unwrap();
            let mut tank = if substeps {
                GeometricTank::with_interface_substeps(sim)
            } else {
                GeometricTank::new(sim)
            }
            .unwrap();
            let step = tank.step(DT, |_| false).unwrap();
            let r = step.transport;
            let out = r.open_exchange[0][exit];
            // With one momentum step the pressure face can only export
            // half of its half-cell. With substeps the whole film can go.
            let available = if substeps { film } else { 0.25 * film };
            let flux = layer * (DT * SPEED / H).min(available);
            assert_eq!(step.dt, DT);
            assert!(
                (out.volume_out_m3[0] - flux).abs() < 1e-13,
                "{exit} {film} {out:?}"
            );
            assert!((r.phase_volumes[0] + out.volume_out_m3[0] - film * layer).abs() < 1e-13);
            assert!(r.mass_courant <= 0.5);
            let gas = layer * DT * SPEED / H - flux;
            assert!((out.volume_out_m3[1] - gas).abs() < 1e-13);
            let speed = if entry == 0 { SPEED } else { -SPEED };
            let mass = pair.liquid().density() * flux + pair.gas().density() * gas;
            assert!((out.momentum_out_kg_m_s[0] - mass * speed).abs() < 1e-11);
            assert!(
                tank.state()
                    .velocity(Axis::X)
                    .iter()
                    .all(|u| (u - speed).abs() < 1e-9)
            );
            if substeps && film == 0.05 {
                assert!(r.momentum_substeps > 1);
            }
        }
    }
}

#[test]
fn water_crosses_an_irregular_obstacle_passage_and_balances_both_openings() {
    let grid = GridGeometry::new([10, 8, 6], [H; 3], [0.; 3]).unwrap();
    let mask = SolidMask::from_cells(&grid, [[4, 3, 2], [4, 4, 2], [4, 3, 3], [5, 3, 3]]).unwrap();
    let initial: Vec<_> = (0..grid.cell_len())
        .map(|i| f64::from(i % 10 < 3))
        .collect();
    let sim = Simulation::new_with_solid_mask(
        grid.clone(),
        MaterialPair::water_air(),
        &initial,
        config(),
        duct(0, 0, 1.),
        PressureBackend::Multigrid,
        &mask,
    )
    .unwrap();
    let mut tank = GeometricTank::new(sim).unwrap();
    let mut water = 3. * 8. * 6. * grid.cell_volume();
    let wet = (grid.cell_len() - 4) as f64 * grid.cell_volume();
    for _ in 0..40 {
        let step = tank.step(DT, |_| false).unwrap();
        let r = step.transport;
        let [inflow, outflow] = r.open_exchange[0];
        let through = SPEED * 8. * 6. * H * H * step.dt;
        assert!((inflow.volume_in_m3[0] - through).abs() < 1e-12);
        assert_eq!(inflow.volume_in_m3[1], 0.);
        water += through - outflow.volume_out_m3[0];
        assert!((r.phase_volumes[0] - water).abs() < 1e-12);
        assert!((r.phase_volumes[1] - (wet - water)).abs() < 1e-12);
        assert!(r.dual_continuity_max < 1e-11 && r.cell_continuity_max < 1e-11);
        let mut observed = 0.;
        for (i, &f) in tank.state().liquid_fraction().iter().enumerate() {
            if mask.contains_cell([i % 10, (i / 10) % 8, i / 80]) {
                assert_eq!(f, 0.);
            } else {
                assert!((0.0..=1.0).contains(&f));
                observed += f * grid.cell_volume();
            }
        }
        assert!((observed - water).abs() < 1e-12);
    }
    assert!(
        tank.state()
            .liquid_fraction()
            .iter()
            .enumerate()
            .any(|(i, &f)| i % 10 >= 6 && f > 0.99)
    );
}

#[test]
fn pressure_inflow_does_not_stall_at_a_partially_wet_cell() {
    check_pressure_inflow(false);
    check_pressure_inflow(true);
}

fn check_pressure_inflow(substeps: bool) {
    let grid = GridGeometry::new([8, 4, 4], [H; 3], [0.; 3]).unwrap();
    for entry in 0..2 {
        for fraction in [0.001, 0.01, 0.02, 1.] {
            let film = 0.01;
            let f: Vec<_> = (0..grid.cell_len())
                .map(|i| if i % 8 == 7 * entry { film } else { 1. })
                .collect();
            let mut physics = duct(0, entry, 0.);
            physics.open_boundaries.0[0][entry] = Some(OpenFace::Pressure {
                pressure_pa: 1.,
                inflow: Inflow {
                    liquid_fraction: fraction,
                    temperature_kelvin: 293.15,
                },
            });
            let mut cfg = config();
            cfg.gravity[0] = if entry == 0 { 4. } else { -4. };
            let sim = Simulation::new_with_physics(
                grid.clone(),
                MaterialPair::water_air(),
                &f,
                cfg,
                physics,
            )
            .unwrap();
            let mut tank = if substeps {
                GeometricTank::with_interface_substeps(sim)
            } else {
                GeometricTank::new(sim)
            }
            .unwrap();
            let step = tank.step(DT, |_| false).unwrap();
            assert_eq!(step.dt, DT);
            assert!(
                tank.state()
                    .velocity(Axis::X)
                    .iter()
                    .all(|v| (v.abs() - SPEED).abs() < 1e-9)
            );

            // The first transport with nonzero velocity moves liquid into
            // the first half-cell and exports a water slab from that cell.
            let step = tank.step(DT, |_| false).unwrap();
            let report = step.transport;
            let x = report.open_exchange[0];
            if substeps {
                assert_eq!(step.dt, DT);
                if fraction == 1. {
                    assert!(report.momentum_substeps > 1);
                }
            }
            let volume = SPEED * step.dt * (4. * H).powi(2);
            let initial = (7. + film) * 16. * grid.cell_volume();
            assert!((x[entry].volume_in_m3[0] - volume * fraction).abs() < 1e-12);
            assert!((x[1 - entry].volume_out_m3[0] - volume).abs() < 1e-12);
            assert!((report.phase_volumes[0] - initial + (1. - fraction) * volume).abs() < 1e-12);
            assert!(report.mass_courant <= 0.5);
        }
    }
}

#[test]
fn oscillating_velocity_plane_exports_water_on_the_return_stroke() {
    check_reversal(false);
    check_reversal(true);
}

fn check_reversal(substeps: bool) {
    let grid = GridGeometry::new([8, 4, 4], [H; 3], [0.; 3]).unwrap();
    let period = 0.25;
    let dt = period / 8.;
    let area = (4. * H).powi(2);
    let omega = std::f64::consts::TAU / period;
    let initial: Vec<_> = (0..grid.cell_len())
        .map(|i| if matches!(i % 8, 0 | 7) { 0.5 } else { 0. })
        .collect();
    for entry in 0..2 {
        let mut physics = duct(0, entry, 0.25);
        physics.open_boundaries.0[0][1 - entry] = Some(OpenFace::Pressure {
            pressure_pa: 1.,
            inflow: Inflow {
                liquid_fraction: 0.375,
                temperature_kelvin: 293.15,
            },
        });
        let sim = Simulation::new_with_physics(
            grid.clone(),
            MaterialPair::water_air(),
            &initial,
            config(),
            physics,
        )
        .unwrap();
        let mut run = if substeps {
            OscillatingInlet::with_interface_substeps(sim, period)
        } else {
            OscillatingInlet::with_geometric_phase(sim, period)
        }
        .unwrap();
        let mut water = 16. * grid.cell_volume();
        for k in 0..8 {
            let begin = k as f64 * dt;
            let displacement =
                SPEED / omega * ((omega * begin).cos() - (omega * (begin + dt)).cos());
            let flux = area * displacement.abs();
            let (inlet, fraction) = if k < 4 {
                (entry, 0.25)
            } else {
                (1 - entry, 0.375)
            };
            let step = run.step(dt, |_| false).unwrap();
            assert_eq!(step.dt, dt);
            let faces = step.transport.open_exchange[0];
            assert!((faces[inlet].volume_in_m3[0] - fraction * flux).abs() < 1e-12);
            assert!((faces[1 - inlet].volume_out_m3[0] - flux).abs() < 1e-12);
            water -= (1. - fraction) * flux;
            assert!((step.transport.phase_volumes[0] - water).abs() < 1e-12);
        }
    }
}
