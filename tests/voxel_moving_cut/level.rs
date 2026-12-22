//! A horizontal free surface, fluid and solid translating together.
//! The reference integrates the water and fluid regions independently
//! of the wall mesh and of the geometric transport code.
use super::*;

type Position = [f64; 3];

fn fractions(height: f64, solid: impl Fn(Position, f64) -> f64) -> Vec<f64> {
    (0..512)
        .map(|i| {
            let p = [(i % 8) as f64, (i / 8 % 8) as f64, (i / 64) as f64];
            let wet = 1. - solid(p, 8.);
            if wet == 0. {
                return 0.;
            }
            ((height - p[1]).clamp(0., 1.) - solid(p, height)) / wet
        })
        .collect()
}

fn translate(
    body: &CutCellGeometry,
    height: f64,
    sign: f64,
    reference: impl Fn(f64, f64) -> Vec<f64>,
) {
    let physics = Physics {
        periodic_axes: [true, false, body.spanning_axis() == Some(Axis::Z)],
        ..Default::default()
    };
    let mut tank = setup(
        body,
        &reference(0., height),
        physics,
        config(),
        PressureBackend::Cpu,
    );
    let speed = sign * 0.25;
    let mut wall = REST;
    wall.translation_m_s[0] = speed;
    tank.initialize_velocity(wall, |axis, _| if axis == Axis::X { speed } else { 0. })
        .unwrap();
    let dt = 0.0625;
    for k in 1..=8 {
        let r = tank.step(dt, wall, |_| false).unwrap();
        wall.pivot_m[0] += dt * speed;
        let exact = reference(speed * dt * k as f64 / H, height);
        for (i, (&f, &target)) in tank
            .state()
            .liquid_fraction()
            .iter()
            .zip(&exact)
            .enumerate()
        {
            assert!(
                (f - target).abs() < 1e-11,
                "step {k}, cell {i}, level {height}, speed {speed}, got {f}, expected {target}"
            );
        }
        assert!(r.cumulative_phase_errors_m3.into_iter().all(|v| v < 1e-12));
    }
}

fn box_reference(shift: f64, h: f64) -> Vec<f64> {
    let lo = [2.5, 2.25, 2.25];
    let hi = [5.5, 5.75, 5.75];

    fractions(h, |p, level| {
        (0..3)
            .map(|d| {
                let delta = if d == 0 { shift } else { 0. };
                let upper = if d == 1 { level } else { 8. };
                ((hi[d] + delta).min(p[d] + 1.).min(upper) - p[d].max(lo[d] + delta)).max(0.)
            })
            .product()
    })
}

#[test]
fn a_box_edge_crossing_a_level_surface_keeps_the_geometric_phase_volumes() {
    let body = cut([2.5, 2.25, 2.25], [5.5, 5.75, 5.75]);
    translate(&body, 2.375, 1., box_reference);
    translate(&body, 5.375, -1., box_reference);
}

// In each quadrant the blocked part is a right triangle. Differences
// of four translated triangles give its overlap with a rectangle.
fn diamond(shift: f64, h: f64) -> Vec<f64> {
    fractions(h, |[x, y, _], level| {
        let halves = |a: f64, b: f64| [(a.max(0.), b.max(0.)), ((-b).max(0.), (-a).max(0.))];
        let mut value = 0.;
        let x = x - 4. - shift;
        for (x0, x1) in halves(x, x + 1.) {
            for (y0, y1) in halves(y - 4., level.clamp(y, y + 1.) - 4.) {
                let triangle = |u: f64, v: f64| 0.5 * (1.75 - u - v).max(0.).powi(2);
                value += triangle(x0, y0) - triangle(x0, y1) - triangle(x1, y0) + triangle(x1, y1);
            }
        }
        value
    })
}

fn diamond_body() -> CutCellGeometry {
    let mut vertices = Vec::new();
    for z in [0., 8.] {
        for [x, y] in [[4., 2.25], [5.75, 4.], [4., 5.75], [2.25, 4.]] {
            vertices.push([H * x, H * y, H * z]);
        }
    }
    let mut triangles = vec![[0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7]];
    for i in 0..4 {
        let j = (i + 1) % 4;
        triangles.extend([[i, j, j + 4], [i, j + 4, i + 4]]);
    }
    let mesh = CollisionMesh::new(vertices, triangles, MeshPolicy::ConvexSolid).unwrap();
    CutCellGeometry::from_periodic_prism(&grid(), &mesh, Axis::Z, LIMIT).unwrap()
}
#[test]
fn an_inclined_wall_uncovering_a_face_keeps_the_water_wedge() {
    let body = diamond_body();
    translate(&body, 3.25, 1., diamond);
    translate(&body, 4.375, -1., diamond);
}

fn check_balance(
    body: &CutCellGeometry,
    low: &[f64],
    volume: f64,
    below: f64,
    backend: PressureBackend,
) {
    use rheon::voxel_material::GeometricTank;
    let pair = MaterialPair::water_air();
    let physics = Physics {
        periodic_axes: [false, false, body.spanning_axis() == Some(Axis::Z)],
        ..Default::default()
    };
    for high in [false, true] {
        let mut cfg = config();
        let gravity = if high { 9.81 } else { -9.81 };
        cfg.gravity[1] = gravity;
        let initial: Vec<_> = low.iter().map(|&f| if high { 1. - f } else { f }).collect();
        let sim =
            Simulation::new_with_cut_cells(grid(), pair, &initial, cfg, physics, backend, body)
                .unwrap();
        let mut tank = GeometricTank::new(sim).unwrap();
        let water = if high { volume - below } else { below };
        let displaced = water * pair.liquid().density() + (volume - water) * pair.gas().density();
        let buoyancy = -gravity * H.powi(3) * displaced;
        for k in 1..=8 {
            let report = tank.step(0.001, |_| false).unwrap();
            let load = report.solid_load.unwrap().pressure;
            assert!(
                (load.force_n[1] - buoyancy).abs() < 1e-7,
                "step {k}, force {:?}, expected {buoyancy}",
                load.force_n
            );
            assert!(load.force_n[0].abs() < 1e-7 && load.force_n[2].abs() < 1e-7);
            assert!(load.torque_n_m.iter().all(|t| t.abs() < 1e-8), "{load:?}");
            for axis in AXES {
                let peak = tank
                    .state()
                    .velocity(axis)
                    .iter()
                    .map(|u| u.abs())
                    .fold(0., f64::max);
                assert!(peak < 1e-8, "step {k}, axis {axis:?}, peak {peak}");
            }
        }
    }
}

#[test]
fn a_level_interface_preserves_rest_and_buoyancy_at_the_edges_of_a_box() {
    let body = cut([2.5, 2.25, 2.25], [5.5, 5.75, 5.75]);
    for height in [2.375, 5.375] {
        check_balance(
            &body,
            &box_reference(0., height),
            3. * 3.5 * 3.5,
            3. * 3.5 * (height - 2.25),
            PressureBackend::Cpu,
        );
    }
}

#[test]
fn hydrostatic_pressure_integrates_an_inclined_wall_through_the_interface() {
    let body = diamond_body();
    for height in [2.625_f64, 3.625, 4.375, 5.125] {
        let area = 2. * 1.75f64.powi(2);
        let below = if height <= 4. {
            (height - 2.25).powi(2)
        } else {
            area - (5.75 - height).powi(2)
        };
        check_balance(
            &body,
            &diamond(0., height),
            8. * area,
            8. * below,
            PressureBackend::Multigrid,
        );
    }
}

#[test]
fn a_submerged_edge_keeps_hydrostatic_balance_during_translation() {
    let body = cut([2.5, 2.25, 2.25], [5.5, 5.75, 5.75]);
    let physics = Physics {
        periodic_axes: [true, false, false],
        ..Default::default()
    };
    let mut cfg = config();
    cfg.gravity[1] = -9.81;
    let height = 5.375;
    let mut tank = setup(
        &body,
        &box_reference(0., height),
        physics,
        cfg,
        PressureBackend::Cpu,
    );
    let mut wall = REST;
    wall.translation_m_s[0] = 0.25;
    tank.initialize_velocity(wall, |axis, _| if axis == Axis::X { 0.25 } else { 0. })
        .unwrap();
    let dt = 1. / 512.;
    for k in 1..=16 {
        tank.step(dt, wall, |_| false).unwrap();
        wall.pivot_m[0] += dt * 0.25;
        let expected = box_reference(0.25 * dt * k as f64 / H, height);
        assert!(
            tank.state()
                .liquid_fraction()
                .iter()
                .zip(expected)
                .all(|(&a, b)| (a - b).abs() < 1e-10)
        );
        for axis in [Axis::Y, Axis::Z] {
            assert!(tank.state().velocity(axis).iter().all(|u| u.abs() < 1e-8));
        }
    }
}
