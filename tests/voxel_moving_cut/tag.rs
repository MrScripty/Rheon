//! Distinct donors in two counterpropagating air streams on one MAC face.
use super::*;

fn tank(f: f64, limit: usize) -> Result<MovingCutTank, Error> {
    let divider = box_mesh([1.5, 3.25, 1.5], [6.5, 3.75, 6.5]);
    let grid = GridGeometry::new([8, 7, 8], [H; 3], [0.; 3]).unwrap();
    MovingCutTank::new_with_fragmented_shell(
        grid,
        MaterialPair::water_air(),
        &[f; 448],
        Config {
            memory_limit: limit,
            ..config()
        },
        Physics::default(),
        PressureBackend::Cpu,
        &divider,
    )
}

#[test]
fn labels_cross_the_two_openings_of_a_face_with_zero_net_volume() {
    for sign in [1., -1.] {
        for water in [0., 0.375] {
            let mut flow = tank(water, LIMIT).unwrap();
            // Driving two vertical columns in opposite directions, above
            // and below the plate, gives antisymmetric aperture speeds.
            flow.initialize_velocity(REST, |a, [x, y, z]| {
                if a == Axis::Y && (3..=4).contains(&y) && z == 3 {
                    match x {
                        3 => H * sign,
                        4 => -H * sign,
                        _ => 0.,
                    }
                } else {
                    0.
                }
            })
            .unwrap();
            let face = flow
                .state()
                .geometry()
                .face_index(Axis::X, [4, 3, 3])
                .unwrap();
            let panels: Vec<_> = flow
                .fragment_apertures()
                .filter(|p| p.axis == Axis::X && p.face == face)
                .collect();
            assert_eq!(panels.len(), 2);
            assert!(panels[0].velocity_m_s * panels[1].velocity_m_s < -1e-8);
            let net = panels
                .iter()
                .map(|p| p.area_m2 * p.velocity_m_s)
                .sum::<f64>();
            assert!(net.abs() < 1e-13);
            let labels = [1., 0.375];
            flow.enable_gas_tag(&[0.; 448], [[0.; 2]; 3]).unwrap();
            flow.initialize_fragment_gas_tags(|part| {
                panels
                    .iter()
                    .zip(labels)
                    .find_map(|(p, label)| {
                        let upstream = if p.velocity_m_s > 0. { p.low } else { p.high };
                        (upstream == (part.cell, part.part)).then_some(label * (1. - water))
                    })
                    .unwrap_or(0.)
            })
            .unwrap();
            let dt = 1. / 256.;
            flow.step(dt, REST, |_| false).unwrap();
            let report = flow.gas_tag_report().unwrap();
            assert!(report.balance_error_m3 < 1e-15);
            for (p, label) in panels.iter().zip(labels) {
                let downstream = if p.velocity_m_s > 0. { p.high } else { p.low };
                let r = flow
                    .fragments()
                    .find(|q| (q.cell, q.part) == downstream)
                    .unwrap();
                let want = label * (1. - water) * dt * p.area_m2 * p.velocity_m_s.abs();
                let got = r.volume_m3 * r.tagged_gas_fraction.unwrap();
                assert!((got - want).abs() < 1e-10 * want, "{got:e} != {want:e}");
            }
        }
    }
}

#[test]
fn gas_tag_memory_is_charged_to_initial_parts_and_the_trial_layout() {
    let zero = [0.; 448];
    let reference = tank(0., LIMIT).unwrap();
    let payload = MovingCutTank::gas_tag_payload(reference.state()).unwrap();
    let retained = reference.allocated_bytes();
    let required = retained + payload;
    let mut tight = tank(0., required - 1).unwrap();
    let before = tight.fragments().collect::<Vec<_>>();
    assert!(
        matches!(tight.enable_gas_tag(&zero,[[0.;2];3]), Err(Error::BufferLimit{required:r,limit}) if r==required && limit==required-1)
    );
    assert!(tight.fragments().eq(before));
    assert!(tight.tagged_gas_fraction().is_none());
    assert_eq!(tight.allocated_bytes(), retained);
    let mut exact = tank(0., required).unwrap();
    exact.enable_gas_tag(&zero, [[0.; 2]; 3]).unwrap();
    assert_eq!(exact.allocated_bytes(), required);
    let before = exact.fragments().collect::<Vec<_>>();
    assert!(matches!(
        exact.initialize_fragment_gas_tags(|_| 1.),
        Err(Error::BufferLimit { .. })
    ));
    assert!(matches!(
        exact.step(0.001, REST, |_| false),
        Err(Error::BufferLimit { .. })
    ));
    assert!(exact.fragments().eq(before));
    assert_eq!(exact.tagged_gas_fraction(), Some(zero.as_slice()));
    assert_eq!(exact.allocated_bytes(), required);
}

#[test]
fn a_trace_crosses_the_whole_chain_of_newly_open_cells() {
    // The top and bottom of the plate start on grid faces. Translation
    // uncovers a row with upstream neighbors later in the iteration.
    for (water, concentration) in [
        (0.375, 1e-300),
        (1e-16, 0.5),
        (1. - f64::EPSILON, 0.5),
        (1e-16, 1.),
    ] {
        let air = Some(OpenFace::Pressure {
            pressure_pa: 0.,
            inflow: Inflow {
                liquid_fraction: water,
                temperature_kelvin: 293.15,
            },
        });
        let mut physics = Physics::default();
        physics.open_boundaries.0 = [[air; 2]; 3];
        let plate = box_mesh([1.5, 3., 1.5], [26.5, 4., 6.5]);
        let mut flow = MovingCutTank::new_with_fragmented_shell(
            GridGeometry::new([28, 8, 8], [H; 3], [0.; 3]).unwrap(),
            MaterialPair::water_air(),
            &[water; 28 * 8 * 8],
            config(),
            physics,
            PressureBackend::Cpu,
            &plate,
        )
        .unwrap();
        let initial: Vec<_> = flow
            .state()
            .cut_cell_geometry()
            .unwrap()
            .fluid_volumes()
            .iter()
            .map(|&v| {
                if v > 0. {
                    concentration * (1. - water)
                } else {
                    0.
                }
            })
            .collect();
        flow.enable_gas_tag(&initial, [[concentration; 2]; 3])
            .unwrap();
        let wall = RigidWallVelocity {
            translation_m_s: [-H, H, 0.],
            ..REST
        };
        flow.initialize_velocity(wall, |axis, _| match axis {
            Axis::X => -H,
            Axis::Y => H,
            Axis::Z => 0.,
        })
        .unwrap();
        let step = flow.step(0.24, wall, |_| false).unwrap();
        assert!(step.transport.implicit_cells >= 96);
        let after = flow.state();
        let tags = flow.tagged_gas_fraction().unwrap();
        for (i, &v) in after
            .cut_cell_geometry()
            .unwrap()
            .fluid_volumes()
            .iter()
            .enumerate()
        {
            if v > 0. {
                if concentration == 1. {
                    assert_eq!(tags[i], 1. - after.liquid_fraction()[i]);
                }
                assert!(
                    (after.liquid_fraction()[i] / water - 1.).abs() < 1e-12,
                    "water at {i}"
                );
                assert!(
                    (tags[i] / (concentration * (1. - water)) - 1.).abs() < 1e-12,
                    "gas at {i}"
                );
            }
        }
        let tag = flow.gas_tag_report().unwrap();
        assert!(
            (tag.volume_m3 / concentration / step.transport.phase_volumes[1] - 1.).abs() < 1e-12
        );
    }
}
