//! Several independently moving shells use the same pressure and phase fields.
use super::*;
use rheon::CutCellError;

const NX: usize = 28;
const STILL: RigidWallVelocity = RigidWallVelocity::STATIONARY;
const DT: f64 = 0.125;

fn cut_set(starts: &[f64]) -> CutCellGeometry {
    let grid = GridGeometry::new([NX as u64, 8, 8], [H; 3], [0.; 3]).unwrap();
    let meshes = starts
        .iter()
        .map(|&x| box_mesh([x, 2.25, 2.25], [x + 3., 5.75, 5.75]))
        .collect::<Vec<_>>();
    CutCellGeometry::from_closed_bodies(&grid, &meshes.iter().collect::<Vec<_>>(), LIMIT).unwrap()
}

fn physics(f: f64, g: f64, u: f64) -> Physics<'static> {
    let mut p = Physics::default();
    let inlet = |liquid_fraction| Inflow {
        liquid_fraction,
        temperature_kelvin: 293.15,
    };
    p.open_boundaries.0[0] = [
        Some(OpenFace::VelocityInlet {
            speed_m_s: u,
            inflow: inlet(f),
        }),
        Some(OpenFace::Pressure {
            pressure_pa: 0.,
            inflow: inlet(g),
        }),
    ];
    p
}

fn build(
    cut: &CutCellGeometry,
    fields: impl Fn(usize) -> f64,
    p: Physics,
    backend: PressureBackend,
) -> Simulation {
    let water: Vec<_> = (0..cut.geometry().cell_len()).map(fields).collect();
    Simulation::new_with_cut_cells(
        cut.geometry().clone(),
        MaterialPair::water_air(),
        &water,
        config(),
        p,
        backend,
        cut,
    )
    .unwrap()
}

fn uniform_motion(u: f64) -> RigidWallVelocity {
    RigidWallVelocity {
        translation_m_s: [u, 0., 0.],
        ..STILL
    }
}

fn verify_front(tank: &MovingCutTank, front: f64, speed: f64) {
    let s = tank.state();
    let cut = s.cut_cell_geometry().unwrap();
    for (i, &f) in s.liquid_fraction().iter().enumerate() {
        let exact = if cut.fluid_volumes()[i] == 0. {
            0.
        } else {
            (front - (i % NX) as f64).clamp(0., 1.)
        };
        assert!(
            (f - exact).abs() < 1e-9,
            "front {front}, cell {i}, got {f} expected {exact}"
        );
    }
    for a in AXES {
        for (&u, &area) in s.velocity(a).iter().zip(cut.open_areas(a)) {
            let exact = if a == Axis::X && area > 0. { speed } else { 0. };
            assert!((u - exact).abs() < 1e-8, "{a:?} speed {u} expected {exact}");
        }
    }
}

#[test]
fn a_retry_resamples_both_motions_and_publishes_only_the_accepted_time() {
    let cut = cut_set(&[2.25, 16.25]);
    let speed = 0.25;
    let init = |i: usize| (3.25 - (i % NX) as f64).clamp(0., 1.);
    let sim = build(&cut, init, physics(1., 0., speed), PressureBackend::Cpu);
    let mut tank = MovingCutTank::new(sim).unwrap();
    tank.initialize_body_velocities(&[uniform_motion(speed); 2], |a, _| {
        if a == Axis::X { speed } else { 0. }
    })
    .unwrap();
    assert!(matches!(
        tank.step_up_to(DT, |_| STILL, |_| false),
        Err(Error::InvalidSolidMotion)
    ));
    let trial = 1.5 * DT;
    let mut calls = Vec::new();
    let mut sample = |i, dt| {
        calls.push((i, dt));
        // The full interval would exceed the half-cell travel limit.
        uniform_motion(if dt > trial { 2. * speed } else { speed })
    };
    let r = tank
        .step_bodies_up_to(2. * trial, &mut sample, |_| false)
        .unwrap();
    assert_eq!(
        calls,
        [(0, 2. * trial), (1, 2. * trial), (0, trial), (1, trial)]
    );
    assert_eq!(
        (r.generation, r.time, r.dt, r.retries),
        (1, trial, trial, 1)
    );
    verify_front(&tank, 3.25 + trial * speed / H, speed);
    let before = tank.allocated_bytes();
    let mut sampled = 0;
    let err = tank
        .step_bodies_up_to(
            2. * trial,
            |_, _| {
                sampled += 1;
                uniform_motion(speed)
            },
            |stage| stage == Stage::BeforeTransport,
        )
        .unwrap_err();
    assert_eq!(err, Error::Cancelled);
    assert_eq!(sampled, 2);
    assert_eq!(tank.allocated_bytes(), before);
    assert_eq!(tank.state().generation(), 1);
    assert_eq!(tank.last_report().unwrap().retries, 1);
    verify_front(&tank, 3.25 + trial * speed / H, speed);
}

#[test]
fn both_meshes_and_a_sharp_front_translate_under_prescribed_throughflow() {
    let cut = cut_set(&[2.25, 16.25]);
    let speed = 0.25;
    for start in [3.25, 17.25] {
        let init = |i: usize| (start - (i % NX) as f64).clamp(0., 1.);
        let sim = build(
            &cut,
            init,
            physics(1., 0., speed),
            PressureBackend::Multigrid,
        );
        let mut tank = MovingCutTank::new(sim).unwrap();
        let walls = [uniform_motion(speed); 2];
        let report = tank
            .initialize_body_velocities(&walls, |a, _| if a == Axis::X { speed } else { 0. })
            .unwrap();
        assert!(report.actual_divergence_max < 1e-8);
        let mut changes = [0, 0];
        for k in 1..=6 {
            let r = tank
                .step_bodies(DT, &walls, |_| false)
                .unwrap_or_else(|e| panic!("{start}, {k}: {e:?}"));
            assert!(r.cumulative_phase_errors_m3.iter().all(|&x| x < 1e-11));
            assert!((r.transport.open_exchange[0][0].volume_in_m3[0] - speed * DT).abs() < 1e-12);
            assert!((r.transport.open_exchange[0][1].volume_out_m3[1] - speed * DT).abs() < 1e-12);
            changes[0] += r.transport.new_fluid_cells;
            changes[1] += r.transport.new_dry_cells;
            verify_front(&tank, start + 0.25 * k as f64, speed);
        }
        assert!(changes.iter().all(|&n| n > 0));
    }
}

// Integrate the measured open flux and the analytical prescribed wall
// velocities independently. Use the known X positions to assign patches.
fn check_flow(tank: &MovingCutTank, walls: &[RigidWallVelocity; 3]) {
    let s = tank.state();
    let cut = s.cut_cell_geometry().unwrap();
    let grid = s.geometry();
    let mut flux = vec![0.; grid.cell_len()];
    for (i, patch) in cut.walls().iter().enumerate() {
        let [x, y, z] = patch.centroid_m;
        let id = if x < 8. * H {
            0
        } else if x < 17. * H {
            1
        } else {
            2
        };
        assert_eq!(cut.wall_body(i), Some(id));
        let w = walls[id];
        let [cx, cy, cz] = w.pivot_m;
        let [a, b, c] = w.angular_velocity_rad_s;
        let rot = [
            b * (z - cz) - c * (y - cy),
            c * (x - cx) - a * (z - cz),
            a * (y - cy) - b * (x - cx),
        ];
        for (d, r) in rot.into_iter().enumerate() {
            flux[patch.cell] -= (w.translation_m_s[d] + r) * patch.area_vector_m2[d];
        }
    }
    for (i, q) in flux.iter_mut().enumerate() {
        let p = [i % NX, i / NX % 8, i / (NX * 8)];
        for (d, a) in AXES.into_iter().enumerate() {
            let mut hi = p;
            hi[d] += 1;
            let face = |p| {
                let j = grid.face_index(a, p).unwrap();
                cut.open_areas(a)[j] * s.velocity(a)[j]
            };
            *q += face(hi) - face(p);
        }
        assert!(q.abs() < 3e-10, "cell {i}, mismatch {q:e}");
    }
}

#[test]
fn a_fixed_part_translation_and_rotation_share_one_conservative_pressure_solve() {
    let cut = cut_set(&[2.25, 10.875, 19.25]);
    let f = 0.375;
    let sim = build(&cut, |_| f, physics(f, f, 0.08), PressureBackend::Cpu);
    let mut tank = MovingCutTank::new(sim).unwrap();
    let mut walls = [
        STILL,
        uniform_motion(0.25),
        RigidWallVelocity {
            translation_m_s: [-0.05, 0.015, 0.],
            angular_velocity_rad_s: [0., -0.4, 0.],
            pivot_m: cut.body_centroid_m(2).unwrap(),
        },
    ];
    let mut charge = vec![0.; cut.geometry().cell_len()];
    for (tag, &v) in charge.iter_mut().zip(cut.fluid_volumes()) {
        if v > 0. {
            *tag = 1. - f;
        }
    }
    let mut reservoir = [[0.; 2]; 3];
    reservoir[0] = [1.; 2];
    tank.enable_gas_tag(&charge, reservoir).unwrap();
    tank.initialize_body_velocities(&walls, |_, _| 0.).unwrap();
    check_flow(&tank, &walls);
    let dt = 1. / 32.;
    let mut births = 0;
    for k in 1..=6 {
        let r = tank
            .step_bodies(dt, &walls, |_| false)
            .unwrap_or_else(|e| panic!("{k}: {e:?}"));
        births += r.transport.new_fluid_cells;
        assert!(r.cumulative_phase_errors_m3.iter().all(|&x| x < 1e-11));
        let end = tank.state().cut_cell_geometry().unwrap();
        for (i, w) in walls.iter_mut().enumerate() {
            assert!(
                (cut.body_volume_m3(i).unwrap() - end.body_volume_m3(i).unwrap()).abs() < 1e-13
            );
            for d in 0..3 {
                w.pivot_m[d] += dt * w.translation_m_s[d];
                let expected =
                    cut.body_centroid_m(i).unwrap()[d] + k as f64 * dt * w.translation_m_s[d];
                assert!((end.body_centroid_m(i).unwrap()[d] - expected).abs() < 1e-13);
            }
        }
        check_flow(&tank, &walls);
        let tags = tank.tagged_gas_fraction().unwrap();
        for (i, &v) in end.fluid_volumes().iter().enumerate() {
            let a = tank.state().liquid_fraction()[i];
            if v == 0. {
                assert_eq!((a, tags[i]), (0., 0.));
            } else {
                assert!((a - f).abs() < 1e-10, "{k} {i} {a}");
                assert!((tags[i] + a - 1.).abs() < 1e-10);
            }
        }
    }
    assert!(births > 0);
}

#[test]
fn long_parallel_plates_can_shear_a_gap_without_a_full_fluid_cell() {
    let grid = GridGeometry::new([14; 3], [H; 3], [0.; 3]).unwrap();
    let a = box_mesh([3.25, 2.25, 2.25], [6.25, 11.75, 11.75]);
    let b = box_mesh([7.5, 2.25, 2.25], [10.5, 11.75, 11.75]);
    let cut = CutCellGeometry::from_closed_bodies(&grid, &[&a, &b], LIMIT).unwrap();
    let sim = build(&cut, |_| 0.4, Physics::default(), PressureBackend::Cpu);
    let mut tank = MovingCutTank::new(sim).unwrap();
    let walls = [-0.04, 0.04].map(|u| RigidWallVelocity {
        translation_m_s: [0., u, 0.],
        ..STILL
    });
    tank.initialize_body_velocities(&walls, |_, _| 0.).unwrap();
    let r = tank.step_bodies(1. / 32., &walls, |_| false).unwrap();
    assert!(r.cumulative_phase_errors_m3.iter().all(|&x| x < 1e-11));
    assert!(r.viscosity.work_error.abs() <= r.viscosity.work_budget);
    for x in [6, 7] {
        let center = grid.cell_index([x, 7, 7]).unwrap();
        assert!((tank.state().liquid_fraction()[center] - 0.4).abs() < 1e-10);
    }
}

#[test]
fn two_thin_plates_keep_separate_pressures_and_their_own_wall_velocities() {
    let grid = GridGeometry::new([14; 3], [H; 3], [0.; 3]).unwrap();
    let fixed = box_mesh([2.25, 4.3, 2.5], [5.75, 4.7, 11.5]);
    let turning = box_mesh([8.25, 8.3, 2.5], [11.75, 8.7, 11.5]);
    let f = 0.375;
    let velocity = 0.0625;
    let moving = RigidWallVelocity {
        pivot_m: [10. * H, 8.5 * H, 7. * H],
        translation_m_s: [0., velocity, 0.],
        angular_velocity_rad_s: [0., 0.3, 0.],
    };
    let initial = vec![f; grid.cell_len()];
    let mut tanks = Vec::new();
    for (meshes, mut walls) in [
        ([&fixed, &turning], [STILL, moving]),
        ([&turning, &fixed], [moving, STILL]),
    ] {
        let mut tank = MovingCutTank::new_with_fragmented_bodies(
            grid.clone(),
            MaterialPair::water_air(),
            &initial,
            config(),
            physics(f, f, 0.08),
            PressureBackend::Multigrid,
            &meshes,
        )
        .unwrap();
        tank.initialize_body_velocities(&walls, |_, _| 0.).unwrap();
        let dt = 1. / 32.;
        for _ in 0..2 {
            let r = tank.step_bodies(dt, &walls, |_| false).unwrap();
            for w in &mut walls {
                w.pivot_m[1] += dt * w.translation_m_s[1];
            }
            assert!(
                r.cumulative_phase_errors_m3
                    .into_iter()
                    .all(|e| e.abs() < 1e-11)
            );
            assert!(r.transport.split_cells >= 32);
            for (q, v) in [([3, 4, 6], 0.), ([9, 8, 6], velocity)] {
                let cell = grid.cell_index(q).unwrap();
                let parts = tank
                    .fragments()
                    .filter(|p| p.cell == cell)
                    .collect::<Vec<_>>();
                assert_eq!(parts.len(), 2);
                for p in parts {
                    let id = (p.cell, p.part);
                    let sign = if p.part == 0 { 1. } else { -1. };
                    let expected = 0.3 + sign * v * r.time / H;
                    assert!((p.volume_m3 / H.powi(3) - expected).abs() < 1e-11);
                    assert!((p.liquid_fraction - f).abs() < 1e-10);
                    let flux = tank
                        .fragment_apertures()
                        .map(|a| {
                            let out = f64::from(a.low == id) - f64::from(a.high == id);
                            out * a.area_m2 * a.velocity_m_s
                        })
                        .sum::<f64>();
                    assert!(
                        (flux + sign * v * H * H).abs() < 1e-10,
                        "{id:?} net {flux:e}"
                    );
                }
            }
        }
        tanks.push(tank);
    }
    for axis in AXES {
        let speeds = |i: usize| tanks[i].state().velocity(axis);
        for (&u, &v) in speeds(0).iter().zip(speeds(1)) {
            assert!((u - v).abs() < 1e-8, "{axis:?} {u} {v}");
        }
    }
}

#[test]
fn a_bad_body_count_or_close_approach_rolls_back_all_poses() {
    let cut = cut_set(&[3.25, 7.5]);
    let sim = build(&cut, |_| 0.4, Physics::default(), PressureBackend::Cpu);
    let mut tank = MovingCutTank::new(sim).unwrap();
    let charge = tank.allocated_bytes();
    assert!(matches!(
        tank.step(DT, STILL, |_| false),
        Err(Error::InvalidSolidMotion)
    ));
    assert!(matches!(
        tank.initialize_body_velocities(&[], |_, _| 0.),
        Err(Error::InvalidSolidMotion)
    ));
    assert!(matches!(
        tank.step_bodies(DT, &[STILL, uniform_motion(-0.375)], |_| false),
        Err(Error::MovingGeometry(CutCellError::BodyClearance))
    ));
    assert!(matches!(
        tank.step_bodies(DT, &[STILL, uniform_motion(0.75)], |_| false),
        Err(Error::Courant { .. })
    ));
    let valid = [STILL, uniform_motion(0.125)];
    let err = tank
        .step_bodies(DT, &valid, |s| s == Stage::BeforeCommit)
        .unwrap_err();
    assert_eq!(err, Error::Cancelled);
    assert!(tank.last_report().is_none());
    assert_eq!(tank.allocated_bytes(), charge);
    assert_eq!(tank.state().generation(), 0);
    assert_eq!(tank.state().cut_cell_geometry(), Some(&cut));
    tank.step_bodies(DT, &valid, |_| false).unwrap();
    let end = tank.state().cut_cell_geometry().unwrap();
    assert_eq!(end.body_source(0), cut.body_source(0));
    assert_ne!(end.body_source(1), cut.body_source(1));
}
