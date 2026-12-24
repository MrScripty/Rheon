//! Triangle shells with a sharp edge that crosses a cell face. Areas in
//! the extruded sections below follow from independent plane geometry.
use super::*;

const DX: f64 = 0.1;
const U: [f64; 3] = [0.185, 0.103, 0.24];
const A: f64 = 0.375;

fn profile(octagon: bool, angle: f64, time: f64) -> CollisionMesh {
    let ring: Vec<[f64; 2]> = if octagon {
        (0..8)
            .map(|i| {
                let (s, c) = (i as f64 * std::f64::consts::FRAC_PI_4).sin_cos();
                [2.23 * c, 1.91 * s]
            })
            .collect()
    } else {
        vec![
            [-2.1, -2.1],
            [2.1, -2.1],
            [2.1, -0.21],
            [-0.21, -0.21],
            [-0.21, 2.1],
            [-2.1, 2.1],
        ]
    };
    let n = ring.len();
    let (s, c) = angle.to_radians().sin_cos();
    let mut vertices = Vec::new();
    for z in [2.73, 7.12] {
        for &[x, y] in &ring {
            vertices.push([
                DX * (4.63 + c * x - s * y) + time * U[0],
                DX * (4.47 + s * x + c * y) + time * U[1],
                DX * z + time * U[2],
            ]);
        }
    }
    let mut triangles = Vec::new();
    for i in 0..n {
        let j = (i + 1) % n;
        triangles.extend([[i, j, j + n], [i, j + n, i + n]]);
        if i > 0 && j != 0 {
            triangles.extend([[0, j, i], [n, i + n, j + n]]);
        }
    }
    CollisionMesh::new(vertices, triangles, MeshPolicy::TwoSidedSurface).unwrap()
}

fn setup(mesh: &CollisionMesh, physics: Physics, liquid: &[f64]) -> Result<MovingCutTank, Error> {
    let grid = GridGeometry::new([10; 3], [DX; 3], [0.; 3]).unwrap();
    MovingCutTank::new_with_fragmented_shell(
        grid,
        MaterialPair::water_air(),
        liquid,
        config(),
        physics,
        PressureBackend::Cpu,
        mesh,
    )
}

fn opened(f: f64) -> Physics<'static> {
    let mut physics = Physics::default();
    physics.open_boundaries.0 = [[Some(OpenFace::Pressure {
        pressure_pa: 0.,
        inflow: Inflow {
            liquid_fraction: f,
            temperature_kelvin: 293.15,
        },
    }); 2]; 3];
    physics
}

fn speed(axis: Axis) -> f64 {
    match axis {
        Axis::X => U[0],
        Axis::Y => U[1],
        Axis::Z => U[2],
    }
}

fn through(mesh: &CollisionMesh, dt: f64) -> MovingCutTank {
    let mut tank = setup(mesh, opened(A), &[A; 1000]).unwrap();
    let wall = RigidWallVelocity {
        translation_m_s: U,
        ..REST
    };
    tank.initialize_velocity(wall, |axis, _| speed(axis))
        .unwrap();
    let report = tank.step(dt, wall, |_| false).unwrap();
    assert!(
        report
            .cumulative_phase_errors_m3
            .into_iter()
            .all(|e| e.abs() < 1e-11)
    );
    let state = tank.state();
    let cut = state.cut_cell_geometry().unwrap();
    for (i, &v) in cut.fluid_volumes().iter().enumerate() {
        let a = state.liquid_fraction()[i];
        assert!(
            (a - if v > 0. { A } else { 0. }).abs() < 1e-10,
            "cell {i} got {a}"
        );
    }
    for axis in AXES {
        for (i, (&v, &area)) in state
            .velocity(axis)
            .iter()
            .zip(cut.open_areas(axis))
            .enumerate()
        {
            let want = if area > 0. { speed(axis) } else { 0. };
            assert!(
                (v - want).abs() < 1e-9,
                "{axis:?} face {i} got {v}, area {area}"
            );
        }
    }
    for p in tank.fragments() {
        assert!((p.liquid_fraction - A).abs() < 1e-10);
        assert!(p.pressure_pa.unwrap().is_finite());
    }
    for f in tank.fragment_apertures() {
        assert!((f.velocity_m_s - speed(f.axis)).abs() < 1e-9);
    }
    tank
}

#[test]
fn axial_motion_keeps_a_water_front_sharp_across_the_moving_tip() {
    for (octagon, angle, time) in [(true, 0., 0.1), (true, 64., 0.275), (false, 2., 0.2875)] {
        let mesh = profile(octagon, angle, time);
        let mut physics = Physics::default();
        physics.open_boundaries.0[2] = [
            opened(1.).open_boundaries.0[2][0],
            opened(0.).open_boundaries.0[2][1],
        ];
        // The moving interface stays between the two caps, where
        // the wetted cross section is constant through each layer.
        let alpha = |i: usize, t: f64| (4.875 + 2.4 * (time + t) - (i / 100) as f64).clamp(0., 1.);
        let liquid: Vec<_> = (0..1000).map(|i| alpha(i, 0.)).collect();
        let mut tank = setup(&mesh, physics, &liquid).unwrap();
        let wall = RigidWallVelocity {
            translation_m_s: [0., 0., U[2]],
            ..REST
        };
        tank.initialize_velocity(wall, |axis, _| if axis == Axis::Z { U[2] } else { 0. })
            .unwrap();
        for _ in 0..8 {
            let report = tank.step(0.05, wall, |_| false).unwrap();
            assert!(
                report
                    .cumulative_phase_errors_m3
                    .iter()
                    .all(|x| x.abs() < 1e-12)
            );
            let state = tank.state();
            let cut = state.cut_cell_geometry().unwrap();
            for (i, &v) in cut.fluid_volumes().iter().enumerate() {
                if v > 0. {
                    assert!((state.liquid_fraction()[i] - alpha(i, report.time)).abs() < 1e-10);
                }
            }
            for p in tank.fragments() {
                assert!((p.liquid_fraction - alpha(p.cell, report.time)).abs() < 1e-10);
            }
        }
    }
}

#[test]
fn octagonal_tip_creates_two_independent_triangular_controls() {
    let tank = through(&profile(true, 0., 0.06), 0.04);
    let t = 0.1;
    let m = 1.91 / (2.23 * (std::f64::consts::SQRT_2 - 1.));
    let x = 4.63 + 2.23 + 1.85 * t - 7.;
    let y = 4.47 + 1.03 * t - 4.;
    let parts: Vec<_> = tank.fragments().filter(|p| p.cell == 346).collect();
    assert_eq!(parts.len(), 2);
    for (part, w) in [y - m * x, 1. - y - m * x].into_iter().enumerate() {
        let v = 0.5 * w * w / m;
        assert!((parts[part].volume_m3 / DX.powi(3) - v).abs() < 1e-11);
        let mut count = 0;
        for f in tank
            .fragment_apertures()
            .filter(|f| f.low == (346, part) || f.high == (346, part))
        {
            let expected = match f.axis {
                Axis::X => w,
                Axis::Y => w / m,
                Axis::Z => v,
            };
            assert!((f.area_m2 / DX.powi(2) - expected).abs() < 1e-11);
            count += 1;
        }
        assert_eq!(count, 4);
    }
}

#[test]
fn l_bracket_has_a_connected_cap_and_two_pockets_directly_above_it() {
    let tank = through(&profile(false, 2., 0.275), 0.0125);
    assert!(tank.fragments().all(|p| p.cell != 363));
    let mut v: Vec<_> = tank
        .fragments()
        .filter(|p| p.cell == 463)
        .map(|p| p.volume_m3 / DX.powi(3))
        .collect();
    v.sort_by(f64::total_cmp);
    assert_eq!(v.len(), 2);
    for (a, b) in v.into_iter().zip([0.00438848, 0.19062891]) {
        assert!((a - b).abs() < 1e-8, "{a}");
    }
}

#[test]
fn water_advects_through_only_one_triangle_of_a_shared_open_face() {
    let mesh = profile(true, 0., 0.1);
    let mut physics = Physics::default();
    physics.open_boundaries.0[2] = opened(0.).open_boundaries.0[2];
    let mut tank = setup(&mesh, physics, &[0.; 1000]).unwrap();
    let allocated = tank.allocated_bytes();
    let bad = tank.initialize_fragment_fractions(|p| if p.cell == 446 { f64::NAN } else { 1. });
    assert_eq!(bad, Err(Error::InvalidFraction { cell: 446 }));
    assert!(tank.fragments().all(|p| p.liquid_fraction == 0.));
    assert!(tank.state().liquid_fraction().iter().all(|&a| a == 0.));
    let fill = |cell, part| f64::from((cell == 346 || cell == 446) && part == 0);
    tank.initialize_fragment_fractions(|p| fill(p.cell, p.part))
        .unwrap();
    let wall = RigidWallVelocity {
        translation_m_s: [0., 0., 0.05],
        ..REST
    };
    tank.initialize_velocity(wall, |a, _| if a == Axis::Z { 0.05 } else { 0. })
        .unwrap();
    assert!(
        tank.fragments()
            .all(|p| p.liquid_fraction == fill(p.cell, p.part))
    );
    let before: Vec<_> = tank.fragments().collect();
    let volume = before
        .iter()
        .map(|p| p.volume_m3 * p.liquid_fraction)
        .sum::<f64>();
    assert!(volume > 0.);
    let dt = 0.04;
    let failed = tank.step(dt, wall, |s| s == Stage::BeforeCommit);
    assert_eq!(failed.unwrap_err(), Error::Cancelled);
    assert_eq!(tank.allocated_bytes(), allocated);
    assert_eq!(tank.fragments().collect::<Vec<_>>(), before);
    let r = tank.step(dt, wall, |_| false).unwrap();
    assert!((r.transport.phase_volumes[0] - volume).abs() < 1e-13);
    let front = dt * 0.05 / DX;
    let mut count = 0;
    for p in tank.fragments() {
        let want = match (p.cell, p.part) {
            (346, 0) => 1. - front,
            (446, 0) => 1.,
            (546, 0) => front,
            _ => 0.,
        };
        assert!(
            (p.liquid_fraction - want).abs() < 1e-10,
            "{p:?}, expected {want}"
        );
        count += 1;
    }
    assert!(count >= 6);
    assert_eq!(
        tank.initialize_fragment_fractions(|_| 1.),
        Err(Error::InvalidSettings)
    );
}

// Independent Rodrigues rotation from the original vertices. Estimate
// the local volume derivative from either side of the accepted pose.
fn moved(mesh: &CollisionMesh, wall: RigidWallVelocity, t: f64) -> CollisionMesh {
    let w = wall.angular_velocity_rad_s;
    let mag = w.iter().map(|x| x * x).sum::<f64>().sqrt();
    let axis = w.map(|x| x / mag);
    let (s, c) = (t * mag).sin_cos();
    let vertices = mesh
        .vertices()
        .iter()
        .map(|v| {
            let r: [f64; 3] = std::array::from_fn(|d| v[d] - wall.pivot_m[d]);
            let dot = (0..3).map(|d| axis[d] * r[d]).sum::<f64>();
            std::array::from_fn(|d| {
                let a = (d + 1) % 3;
                let b = (d + 2) % 3;
                wall.pivot_m[d]
                    + t * wall.translation_m_s[d]
                    + c * r[d]
                    + s * (axis[a] * r[b] - axis[b] * r[a])
                    + (1. - c) * dot * axis[d]
            })
        })
        .collect();
    CollisionMesh::new(
        vertices,
        mesh.triangles().to_vec(),
        MeshPolicy::TwoSidedSurface,
    )
    .unwrap()
}

#[test]
fn compound_rotation_balances_each_triangular_control_against_its_own_wall() {
    let mesh = profile(true, 0., 0.1);
    let mut tank = setup(&mesh, opened(A), &[A; 1000]).unwrap();
    let wall = RigidWallVelocity {
        angular_velocity_rad_s: [0.4, -0.3, 0.1],
        translation_m_s: [0.01, 0.03, -0.02],
        ..REST
    };
    tank.initialize_velocity(wall, |_, _| 0.).unwrap();
    let mut motion = wall;
    let dt = 1. / 128.;
    let eps = 1e-5;
    let mut peak = 0f64;
    for _ in 0..3 {
        let r = tank.step(dt, motion, |_| false).unwrap();
        motion.pivot_m =
            std::array::from_fn(|d| wall.pivot_m[d] + r.time * wall.translation_m_s[d]);
        let [before, after] = [-eps, eps].map(|delta| {
            let pose = moved(&mesh, wall, r.time + delta);
            setup(&pose, opened(A), &[A; 1000])
                .unwrap()
                .fragments()
                .collect::<Vec<_>>()
        });
        let parts = tank.fragments().collect::<Vec<_>>();
        assert!(parts.len() >= 6);
        assert_eq!(parts.len(), before.len());
        assert_eq!(parts.len(), after.len());
        for (i, p) in parts.iter().enumerate() {
            let id = (p.cell, p.part);
            for q in [&before[i], &after[i]] {
                assert_eq!((q.cell, q.part), id);
            }
            let d_v = (after[i].volume_m3 - before[i].volume_m3) / (2. * eps);
            let flux = tank
                .fragment_apertures()
                .map(|a| {
                    let sign = f64::from(a.low == id) - f64::from(a.high == id);
                    sign * a.area_m2 * a.velocity_m_s
                })
                .sum::<f64>();
            peak = peak.max(d_v.abs());
            assert!((flux + d_v).abs() < 1e-10, "{id:?} {flux} {d_v}");
            assert!((p.liquid_fraction - A).abs() < 1e-10);
        }
        assert!(parts.as_chunks::<2>().0.iter().any(|pair| {
            (pair[0].pressure_pa.unwrap() - pair[1].pressure_pa.unwrap()).abs() > 1e-8
        }));
    }
    assert!(peak > 1e-5);
}

#[test]
fn reentrant_tip_repartitions_and_balances_relative_flux_in_every_control() {
    let mesh = profile(false, 2., 0.2875);
    let mut tank = setup(&mesh, opened(A), &[A; 1000]).unwrap();
    let wall = RigidWallVelocity {
        angular_velocity_rad_s: [-0.4, 0.3, -0.1],
        translation_m_s: [0.01, 0.03, -0.02],
        ..REST
    };
    tank.initialize_velocity(wall, |_, _| 0.).unwrap();
    let mut motion = wall;
    let mut most = 0;
    let mut connected_flux = 0f64;
    for _ in 0..16 {
        let r = tank.step(1. / 128., motion, |_| false).unwrap();
        motion.pivot_m =
            std::array::from_fn(|d| wall.pivot_m[d] + r.time * wall.translation_m_s[d]);
        assert!(
            r.cumulative_phase_errors_m3
                .into_iter()
                .all(|v| v.abs() < 1e-12)
        );
        // The rigid velocity field is solenoidal. Its normal component
        // matches that of the fluid on every impermeable wall. Subtracting
        // it leaves only the measured fluxes on the open polygons.
        let relative = |axis: Axis, x: [f64; 3], area: f64, u: f64| {
            let d = AXES.iter().position(|&a| a == axis).unwrap();
            let a = (d + 1) % 3;
            let b = (d + 2) % 3;
            let spin = motion.angular_velocity_rad_s;
            let rigid = motion.translation_m_s[d] + spin[a] * (x[b] - motion.pivot_m[b])
                - spin[b] * (x[a] - motion.pivot_m[a]);
            area * (u - rigid)
        };
        for part in tank.fragments() {
            most = most.max(tank.fragments().filter(|p| p.cell == part.cell).count());
            let id = (part.cell, part.part);
            let mut flux = 0.;
            for f in tank.fragment_apertures() {
                let sign = f64::from(f.low == id) - f64::from(f.high == id);
                flux += sign * relative(f.axis, f.centroid_m, f.area_m2, f.velocity_m_s);
            }
            for f in tank.fragment_connections().filter(|q| q.cell == part.cell) {
                let sign = f64::from(f.low_part == part.part) - f64::from(f.high_part == part.part);
                let q = relative(f.axis, f.centroid_m, f.area_m2, f.velocity_m_s);
                connected_flux = connected_flux.max(q.abs());
                flux += sign * q;
            }
            assert!(flux.abs() < 1e-10, "{id:?} at {} s, flux {flux}", r.time);
            assert_eq!(part.liquid_fraction, A);
            assert!(part.pressure_pa.unwrap().is_finite());
        }
    }
    // The water around the tip forms two pockets, whatever number of boxes
    // describes them. An internal opening still joins them in some poses.
    assert_eq!(most, 2);
    assert!(connected_flux > 1e-8, "{connected_flux}");
}

#[test]
fn a_horizontal_plate_receives_water_below_and_air_above_from_one_donor() {
    // The two off-center layers make it necessary to clip by the
    // partially blocked face as well as the divider rectangle.
    for h in [4.4, 4.5, 4.6] {
        flush_plate(h, 0.1);
        flush_plate(h, -0.1);
    }
}

fn flush_plate(height: f64, speed: f64) {
    let to_grid = |q: [f64; 3]| q.map(|x| x * DX / H);
    let (lo, hi, receiver) = if speed > 0. {
        (5., 7.25, 445)
    } else {
        (2.75, 5., 444)
    };
    let mesh = box_mesh(to_grid([lo, 4.3, 1.5]), to_grid([hi, 4.7, 8.5]));
    let mut physics = Physics::default();
    physics.open_boundaries.0[0] = opened(0.5).open_boundaries.0[0];
    let water: Vec<_> = (0..1000)
        .map(|i| (height - (i / 10 % 10) as f64).clamp(0., 1.))
        .collect();
    let mut tank = setup(&mesh, physics, &water).unwrap();
    tank.initialize_fragment_fractions(|p| f64::from(p.centroid_m[1] < 0.45))
        .unwrap();
    tank.initialize_velocity(REST, |axis, _| if axis == Axis::X { speed } else { 0. })
        .unwrap();
    let inflow = tank
        .fragment_apertures()
        .filter(|a| {
            a.axis == Axis::X && a.low.0 == 444 && a.high.0 == 445 && a.velocity_m_s * speed > 0.
        })
        .count();
    assert_eq!(inflow, 2);
    let r = tank.step(0.02, REST, |_| false).unwrap();
    assert!(r.cumulative_phase_errors_m3.iter().all(|v| v.abs() < 1e-12));
    let parts = tank
        .fragments()
        .filter(|p| p.cell == receiver)
        .collect::<Vec<_>>();
    assert_eq!(parts.len(), 2);
    for p in parts {
        let expected = f64::from(p.centroid_m[1] < 0.45);
        assert!(
            (p.liquid_fraction - expected).abs() < 1e-10,
            "{speed} {height} {p:?}"
        );
    }
}

#[test]
fn a_subnormal_volume_residual_survives_rotating_partition_changes() {
    let mesh = profile(false, 2., 0.2875);
    let run = |scale: f64| {
        let mut tank = setup(&mesh, opened(A), &[A; 1000]).unwrap();
        let tag = |c: f64| scale * c;
        let inflow = [[0.5, 0.125], [0.25, 1.], [0.75, 0.]];
        let cut = tank.state().cut_cell_geometry().unwrap();
        let initial: Vec<_> = cut
            .fluid_volumes()
            .iter()
            .enumerate()
            .map(|(i, &v)| {
                if v == 0. {
                    0.
                } else {
                    (1. - A) * tag(((i * 17 + 7) % 33) as f64 / 32.)
                }
            })
            .collect();
        tank.enable_gas_tag(&initial, inflow.map(|p| p.map(tag)))
            .unwrap();
        tank.initialize_fragment_gas_tags(|p| {
            (1. - A) * tag(((p.cell * 17 + p.part * 5 + 1) % 17) as f64 / 16.)
        })
        .unwrap();
        let mut wall = RigidWallVelocity {
            translation_m_s: [0.01, 0.03, -0.02],
            angular_velocity_rad_s: [-0.4, 0.3, -0.1],
            ..REST
        };
        tank.initialize_velocity(wall, |_, _| 0.).unwrap();
        for _ in 0..2 {
            let r = tank.step(1. / 128., wall, |_| false).unwrap();
            wall.pivot_m = std::array::from_fn(|d| 0.5 + r.time * wall.translation_m_s[d]);
        }
        tank
    };
    let full = run(1.);
    let scale = 1e-300;
    let trace = run(scale);
    let compare =
        |a: f64, b: f64| assert!((a - b / scale).abs() < 1e-12, "{a} != {b:e} / {scale:e}");
    compare(
        full.gas_tag_report().unwrap().volume_m3,
        trace.gas_tag_report().unwrap().volume_m3,
    );
    for (i, &v) in full.tagged_gas_fraction().unwrap().iter().enumerate() {
        compare(v, trace.tagged_gas_fraction().unwrap()[i]);
    }
    for (a, b) in full.fragments().zip(trace.fragments()) {
        compare(
            a.tagged_gas_fraction.unwrap(),
            b.tagged_gas_fraction.unwrap(),
        );
    }
}
