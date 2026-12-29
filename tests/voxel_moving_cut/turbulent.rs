//! Friction of a turbulent layer on a wall that slides along itself.
use super::*;
use rheon::voxel_material::{CrossingBodies, MaterialProperties};

const RHO: f64 = 1000.;
const NU: f64 = 1e-6;
/// Top of the slab in voxels. It fills the lower end of the tank.
const TOP: f64 = 3.25;

/// Force along X on the slab, sliding at `speed` below water at rest.
fn drag(speed: f64, eddies: bool) -> f64 {
    let water = MaterialProperties::new(RHO, RHO * NU).unwrap();
    let mut tank = MovingCutTank::new_with_crossing_bodies(
        grid(),
        MaterialPair::new(water, water),
        &[1.; 512],
        config(),
        Physics::default(),
        PressureBackend::Cpu,
        CrossingBodies {
            meshes: &[&box_mesh([-2., -2., -2.], [10., TOP, 10.])],
            crossed: [[true; 2], [true, false], [true; 2]],
        },
    )
    .unwrap();
    if eddies {
        tank.enable_large_eddies(0.5).unwrap();
        // Only once.
        assert!(tank.enable_large_eddies(0.5).is_err());
    }
    let wall = RigidWallVelocity {
        translation_m_s: [speed, 0., 0.],
        ..REST
    };
    // Too short for the water to start moving.
    tank.step(1e-3 * H.min(H / speed.abs()), wall, |_| false)
        .unwrap();
    tank.body_loads()[0].viscosity.force_n[0]
}

/// Friction velocity from Reichardt's profile, by bisection.
fn friction_velocity(speed: f64, distance: f64) -> f64 {
    let excess = |u: f64| {
        let y = u * distance / NU;
        let profile =
            (1. + 0.41 * y).ln() / 0.41 + 7.8 * (1. - (-y / 11.).exp() - y / 11. * (-y / 3.).exp());
        u * profile - speed
    };
    let (mut low, mut high) = (0., speed);
    for _ in 0..200 {
        let middle = 0.5 * (low + high);
        if excess(middle) < 0. {
            low = middle;
        } else {
            high = middle;
        }
    }
    low
}

#[test]
fn a_fast_wall_drags_water_by_the_law_of_the_wall() {
    // The first speed above the wall belongs to the middle of the open part.
    let distance = 0.5 * (4. - TOP) * H;
    let area = (8. * H).powi(2);
    for reynolds in [1e4, 1e5, 1e6] {
        let speed = reynolds * NU / distance;
        let expected = -RHO * friction_velocity(speed, distance).powi(2) * area;
        let force = drag(speed, true);
        assert!(
            (force / expected - 1.).abs() < 2e-3,
            "Re {reynolds}: {force} instead of {expected}"
        );
        let linear = -RHO * NU * speed / distance * area;
        let force = drag(speed, false);
        assert!((force / linear - 1.).abs() < 2e-3, "{force} {linear}");
    }
}

#[test]
fn a_slow_wall_keeps_the_linear_profile() {
    let speed = 0.5 * NU / H;
    let [with, without] = [true, false].map(|eddies| drag(speed, eddies));
    assert!((with / without - 1.).abs() < 1e-12, "{with} {without}");
    assert!(drag(-speed, true) + with < 1e-12 * with.abs());
}
