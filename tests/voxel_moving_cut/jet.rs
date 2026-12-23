//! A horizontal plate intercepts a jet at z = 2h. In the first column
//! behind the leading edge it separates a full lower outlet from an
//! empty upper one. The initial upstream waterline is flush with the
//! top of the plate, and rises more slowly. Opening the mask early
//! would send water through the upper outlet.
use super::*;

fn jet(prism: bool, dt: f64, dz: f64) {
    let grid = GridGeometry::new([6; 3], [H; 3], [0.; 3]).unwrap();
    let plate = box_mesh([1., 2.25, 2.], [5., 2.75, 4.]);
    let mut physics = Physics::default();
    physics.open_boundaries.0 = [[Some(OpenFace::Pressure {
        pressure_pa: 0.,
        inflow: Inflow {
            liquid_fraction: 0.,
            temperature_kelvin: 293.15,
        },
    }); 2]; 3];
    let initial: [f64; 216] = std::array::from_fn(|i| {
        let [x, y, z] = [i % 6, i / 6 % 6, i / 36];
        if y != 2 {
            f64::from(y < 2)
        } else if z == 0 || z == 5 || ((2..4).contains(&z) && (1..=4).contains(&x)) {
            0.5
        } else {
            0.75
        }
    });
    let build = if prism {
        MovingCutTank::new_with_fragmented_prism
    } else {
        MovingCutTank::new_with_fragmented_shell
    };
    let mut tank = build(
        grid,
        MaterialPair::water_air(),
        &initial,
        config(),
        physics,
        PressureBackend::Cpu,
        &plate,
    )
    .unwrap();
    tank.initialize_fragment_fractions(|q| f64::from(q.centroid_m[1] < 2.5 * H))
        .unwrap();
    let wall = RigidWallVelocity {
        translation_m_s: [0., H, 0.],
        ..REST
    };
    tank.initialize_velocity(wall, |a, _| match a {
        Axis::X => 0.,
        Axis::Y => 0.5 * H,
        Axis::Z => dz * H,
    })
    .unwrap();
    let r = tank.step(dt, wall, |_| false).unwrap();
    assert!(r.cumulative_phase_errors_m3.into_iter().all(|e| e < 1e-12));
    let mut controls = 0;
    // Both columns inside the plate footprint are symmetric.
    for q in tank.fragments().filter(|q| [86, 87].contains(&q.cell)) {
        controls += 1;
        let low = q.centroid_m[1] < 2.5 * H;
        let width = if low { 0.25 + dt } else { 0.25 - dt };
        assert!((q.volume_m3 / H.powi(3) - width).abs() < 1e-12);
        assert!(
            (q.liquid_fraction - f64::from(low)).abs() < 1e-11,
            "prism={prism}, dt={dt}, jet={dz}, control={q:?}"
        );
    }
    assert_eq!(controls, 4);
}

#[test]
fn synchronized_outlets_keep_the_slow_front_below_the_plate() {
    for prism in [true, false] {
        for (dt, dz) in [(0.125, 2.), (0.0625, 1.), (0.03125, 0.5)] {
            jet(prism, dt, dz);
        }
    }
}
