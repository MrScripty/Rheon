//! A mixed cell on one side of a plate must not sample the other side.
use super::*;

fn across_plate(direction: f64, invert: bool, moving: bool, hidden: f64) -> [f64; 2] {
    let mesh = box_mesh([1.5, 3.375, 1.5], [6.5, 3.625, 6.5]);
    let speed = direction * H;
    let x = |i: usize| if direction > 0. { i } else { 7 - i };
    let phase = |f: f64| if invert { 1. - f } else { f };
    let inlet = usize::from(direction < 0.);
    let mut physics = Physics::default();
    let inflow = Inflow {
        liquid_fraction: phase(1.),
        temperature_kelvin: 293.15,
    };
    physics.open_boundaries.0[0][inlet] = Some(OpenFace::VelocityInlet {
        speed_m_s: H,
        inflow,
    });
    physics.open_boundaries.0[0][1 - inlet] = Some(OpenFace::Pressure {
        pressure_pa: 0.,
        inflow,
    });
    let initial: Vec<_> = (0..512)
        .map(|i| phase((4.875 - x(i % 8) as f64).clamp(0., 1.)))
        .collect();
    let pair = if moving {
        MaterialPair::water_air()
    } else {
        // With a fixed plate the velocity projection is nontrivial.
        // Equal densities isolate reconstruction from pressure feedback.
        let m = rheon::voxel_material::MaterialProperties::new(1., 0.).unwrap();
        MaterialPair::new(m, m)
    };
    let mut tank = MovingCutTank::new_with_fragmented_shell(
        grid(),
        pair,
        &initial,
        config(),
        physics,
        PressureBackend::Cpu,
        &mesh,
    )
    .unwrap();
    let cell = |i, y: usize| x(i) + 8 * (y + 8 * 4);
    let split = cell(4, 3);
    tank.initialize_fragment_fractions(|p| {
        if p.cell == split && p.centroid_m[1] < 3.5 * H {
            phase(hidden)
        } else {
            initial[p.cell]
        }
    })
    .unwrap();
    let wall = RigidWallVelocity {
        translation_m_s: [if moving { speed } else { 0. }, 0., 0.],
        ..REST
    };
    tank.initialize_velocity(wall, |axis, _| if axis == Axis::X { speed } else { 0. })
        .unwrap();
    let report = tank.step(0.125, wall, |_| false).unwrap();
    assert!(report.sweep_projection.actual_divergence_max < 1e-8);
    assert!(
        report
            .cumulative_phase_errors_m3
            .iter()
            .all(|e| e.abs() < 1e-12)
    );
    [4, 5].map(|i| phase(tank.state().liquid_fraction()[cell(i, 4)]))
}

#[test]
fn co_moving_plate_hides_the_opposite_channel_from_a_cartesian_donor() {
    // The exact plug carries a front from 4 7/8 cells to exactly five.
    // Its transverse velocity is zero, so the visible aperture matters
    // to the normal even though no material crosses that aperture.
    for direction in [-1., 1.] {
        for invert in [false, true] {
            let f = across_plate(direction, invert, true, 0.);
            assert!(
                (1. - f[0]).abs() < 1e-12 && f[1].abs() < 1e-12,
                "{direction} {invert} {f:?}"
            );
        }
    }
}

#[test]
fn fixed_plate_hides_the_opposite_channel_from_a_cartesian_donor() {
    let reference = across_plate(1., false, false, 0.875);
    let changed = across_plate(1., false, false, 0.);
    for (a, b) in reference.into_iter().zip(changed) {
        assert!((a - b).abs() < 1e-12, "{reference:?} {changed:?}");
    }
}

fn sheared_plate(
    lo: [f64; 3],
    hi: [f64; 3],
    shear: impl Fn([f64; 3]) -> [f64; 3],
) -> CollisionMesh {
    let mesh = box_mesh(lo, hi);
    CollisionMesh::new(
        mesh.vertices()
            .iter()
            .map(|p| shear(p.map(|u| u / H)).map(|x| x * H))
            .collect(),
        mesh.triangles().to_vec(),
        MeshPolicy::ConvexSolid,
    )
    .unwrap()
}

fn plug(mesh: &CollisionMesh, initial: &[f64], axes: &[usize]) -> MovingCutTank {
    let mut physics = Physics::default();
    for &d in axes {
        physics.open_boundaries.0[d] = [Some(OpenFace::Pressure {
            pressure_pa: 0.,
            inflow: Inflow {
                liquid_fraction: 0.5,
                temperature_kelvin: 293.15,
            },
        }); 2];
    }
    MovingCutTank::new_with_fragmented_shell(
        grid(),
        MaterialPair::water_air(),
        initial,
        config(),
        physics,
        PressureBackend::Cpu,
        mesh,
    )
    .unwrap()
}

fn advance(tank: &mut MovingCutTank, velocity: [f64; 3], dt: f64) {
    let mut wall = REST;
    wall.translation_m_s = velocity.map(|u| u * H);
    tank.initialize_velocity(wall, |a, _| {
        wall.translation_m_s[AXES.iter().position(|&axis| axis == a).unwrap()]
    })
    .unwrap();
    let r = tank.step(dt, wall, |_| false).unwrap();
    assert!(r.sweep_projection.actual_divergence_max < 1e-10);
    assert!(
        r.cumulative_phase_errors_m3
            .into_iter()
            .all(|v| v.abs() < 1e-12)
    );
}

#[test]
fn two_visible_openings_are_weighted_by_area_instead_of_pocket_volume() {
    // The upstream face at X=3 sees 7/16 water and 1/16 gas. The wet
    // area ratio is 7/8 although the wet volume ratio is 5/8. The
    // velocity is parallel to this face. The front moves along Z.
    let mesh = sheared_plate([3., 3.4375, 1.5], [4., 3.9375, 6.5], |[x, y, z]| {
        [x, y - 0.25 * (x - 3.), z]
    });
    let initial: Vec<_> = (0..512)
        .map(|i| (4.875 - (i / 64) as f64).clamp(0., 1.))
        .collect();
    let mut tank = plug(&mesh, &initial, &[2]);
    let split = 3 + 8 * (3 + 8 * 4);
    tank.initialize_fragment_fractions(|p| {
        if p.cell != split {
            return initial[p.cell];
        }
        let [x, y, _] = p.centroid_m.map(|u| u / H);
        f64::from(y < 3.6875 - 0.25 * (x - 3.))
    })
    .unwrap();
    assert!((tank.state().liquid_fraction()[split] - 0.625).abs() < 1e-12);
    let apertures = tank
        .fragment_apertures()
        .filter(|a| a.low.0 == split - 1 && a.high.0 == split);
    assert_eq!(apertures.count(), 2);
    advance(&mut tank, [0., 0., 1.], 0.125);
    let f = tank.state().liquid_fraction();
    assert!((f[split - 1] - 1.).abs() < 1e-12 && f[split - 1 + 64].abs() < 1e-12);
}

#[test]
fn a_level_layer_is_compared_to_the_visible_wedge_only() {
    let mesh = sheared_plate([3.125, 2.5, 1.5], [3.625, 4.5, 6.5], |[x, y, z]| {
        [x + 0.25 * (y - 3.), y, z]
    });
    let split = 3 + 8 * (3 + 8 * 4);
    for (invert, level) in [(false, true), (true, true), (false, false)] {
        let phase = |f: f64| if invert { 1. - f } else { f };
        let initial: Vec<_> = (0..512)
            .map(|i| phase((3.5 - (i / 8 % 8) as f64).clamp(0., 1.)))
            .collect();
        let mut tank = plug(&mesh, &initial, &[0]);
        // In cell (3,3,4) the right-hand fluid section has width
        // 3/8 - y/4 in local coordinates. A level front at y=1/2
        // fills 5/32 out of 1/4, so it presents F=5/8 to (4,3,4).
        tank.initialize_fragment_fractions(|p| {
            if p.cell % 64 != split % 64 || (!level && p.cell != split) {
                return initial[p.cell];
            }
            let [x, y, _] = p.centroid_m.map(|u| u / H);
            phase(if x > 3.375 + 0.25 * (y - 3.) {
                0.625
            } else {
                0.
            })
        })
        .unwrap();
        advance(&mut tank, [1., 0., 0.], 0.0625);
        // Only cell (4,3,4) can supply this receiver in one interval.
        let f = tank.state().liquid_fraction()[split + 2];
        assert!((f - 0.5).abs() < 1e-12, "{invert} {f}");
        // The right wedge supplies its own downstream neighbor through
        // an undivided face. A level fit requires matching the volumes
        // of the neighboring wedges in Z. Changing both fractions from
        // 5/8 to 1/2 contradicts this fit even though their centered
        // difference is still zero. The original tilt must then survive.
        let first = tank.state().liquid_fraction()[split + 1];
        if level {
            assert!((first - 0.5).abs() < 1e-12, "{invert} {first}");
        } else {
            assert!(first < 0.5 - 1e-4, "{first}");
        }
    }
}

#[test]
fn a_single_outlet_transports_a_layer_while_it_drifts_across_the_plate() {
    // Moving the whole system gives exact plug flow. The inner part's
    // one Z outlet transports the mean of the old and new depths.
    for (sign, transverse) in [(1., 0.35), (-1., -0.35)] {
        let (a, b, k, j) = if sign > 0. {
            (3.125, 3.625, 3, 4)
        } else {
            (4.375, 4.875, 4, 3)
        };
        let mesh = box_mesh([1.5, 1.5, a], [6.5, 6.5, b]);
        let phase = |i: usize| (3.65 - (i / 8 % 8) as f64).clamp(0., 1.);
        let initial: Vec<_> = (0..512)
            .map(|i| {
                if (i / 64) as f64 * sign >= k as f64 * sign {
                    phase(i)
                } else {
                    0.
                }
            })
            .collect();
        let mut tank = plug(&mesh, &initial, &[1, 2]);
        let inside = |z: f64| (z / H - 4.) * sign > -0.5;
        tank.initialize_fragment_fractions(|p| {
            if inside(p.centroid_m[2]) {
                phase(p.cell)
            } else {
                0.
            }
        })
        .unwrap();
        let dt = 0.125;
        advance(&mut tank, [0., transverse, sign], dt);
        let cell = |z: usize| 4 + 8 * (3 + 8 * z);
        let expected = 0.65 + transverse * dt;
        let mut n = 0;
        for p in tank.fragments().filter(|p| p.cell == cell(k)) {
            n += 1;
            let v = if inside(p.centroid_m[2]) {
                expected
            } else {
                0.
            };
            assert!((p.liquid_fraction - v).abs() < 1e-12, "{sign} {p:?} {v}");
        }
        assert_eq!(n, 2);
        let received = tank.state().liquid_fraction()[cell(j)];
        assert!(
            (received - expected).abs() < 1e-12,
            "{sign} {received} {expected}"
        );
    }
}
