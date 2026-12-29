//! Friction of a turbulent layer on a wall that slides along itself.
use super::*;
use rheon::voxel_material::{CrossingBodies, MaterialProperties};

const RHO: f64 = 1000.;
const NU: f64 = 1e-6;
/// Top of the slab in voxels. It fills the lower end of the tank.
const TOP: f64 = 3.25;

/// Force along X on the slab, sliding at `speed` below water at rest.
fn drag(speed: f64, eddies: bool) -> f64 {
    let slab = box_mesh([-2., -2., -2.], [10., TOP, 10.]);
    slide(&slab, [speed, 0., 0.], eddies)[0]
}

/// Friction on a solid that slides through the ends of the tank.
fn slide(slab: &CollisionMesh, velocity: [f64; 3], eddies: bool) -> [f64; 3] {
    let water = MaterialProperties::new(RHO, RHO * NU).unwrap();
    let mut tank = MovingCutTank::new_with_crossing_bodies(
        grid(),
        MaterialPair::new(water, water),
        &[1.; 512],
        config(),
        Physics::default(),
        PressureBackend::Cpu,
        CrossingBodies {
            meshes: &[slab],
            crossed: [[true; 2]; 3],
        },
    )
    .unwrap();
    if eddies {
        tank.enable_large_eddies(0.5).unwrap();
        // Only once.
        assert!(tank.enable_large_eddies(0.5).is_err());
    }
    let wall = RigidWallVelocity {
        translation_m_s: velocity,
        ..REST
    };
    // Too short for the water to start moving.
    let speed = velocity.iter().map(|v| v * v).sum::<f64>().sqrt();
    tank.step(1e-3 * H.min(H / speed), wall, |_| false).unwrap();
    tank.body_loads()[0].viscosity.force_n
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
    // The first two layers of faces lie 0.375 and 1.25 voxels above the wall.
    // Their weights around a point one voxel above it are 1 and 3, and the
    // lower one is three quarters open.
    let distance = (0.75 * 0.375 + 3. * 1.25) / 3.75 * H;
    // The linear rule uses the first layer alone.
    let beside = 0.375 * H;
    let area = (8. * H).powi(2);
    for reynolds in [1e4, 1e5, 1e6] {
        let speed = reynolds * NU / distance;
        let expected = -RHO * friction_velocity(speed, distance).powi(2) * area;
        let force = drag(speed, true);
        assert!(
            (force / expected - 1.).abs() < 2e-3,
            "Re {reynolds}: {force} instead of {expected}"
        );
        let linear = -RHO * NU * speed / beside * area;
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

/// Friction on a plate that slides along itself inside a wide tank, at an
/// angle to the voxels. Returns the parts along and across its motion.
fn plate([cos, sin]: [f64; 2]) -> [f64; 2] {
    let water = MaterialProperties::new(RHO, RHO * NU).unwrap();
    let mesh = box_mesh([-10., -0.8, -2.], [10., 0.8, 10.]);
    let vertices = mesh.vertices().iter().map(|&[x, y, z]| {
        let center = 16.1 * H;
        [center + cos * x - sin * y, center + sin * x + cos * y, z]
    });
    let mesh = CollisionMesh::new(
        vertices.collect(),
        mesh.triangles().to_vec(),
        MeshPolicy::ConvexSolid,
    )
    .unwrap();
    let mut tank = MovingCutTank::new_with_crossing_bodies(
        GridGeometry::new([32, 32, 4], [H; 3], [0.; 3]).unwrap(),
        MaterialPair::new(water, water),
        &[1.; 32 * 32 * 4],
        config(),
        Physics::default(),
        PressureBackend::Cpu,
        CrossingBodies {
            meshes: &[&mesh],
            crossed: [[false; 2], [false; 2], [true; 2]],
        },
    )
    .unwrap();
    tank.enable_large_eddies(0.5).unwrap();
    let speed = 1e5 * NU / H;
    let wall = RigidWallVelocity {
        translation_m_s: [speed * cos, speed * sin, 0.],
        ..REST
    };
    tank.step(1e-3 * H / speed, wall, |_| false).unwrap();
    let [x, y, _] = tank.body_loads()[0].viscosity.force_n;
    [x * cos + y * sin, y * cos - x * sin]
}

#[test]
fn a_slanted_wall_has_the_same_friction() {
    let speed = 1e5 * NU / H;
    let area = 2. * 20. * 4. * H * H;
    let expected = -RHO * friction_velocity(speed, H).powi(2) * area;
    // Water also gives way to the ends of the plate, which adds some speed.
    let [straight, _] = plate([1., 0.]);
    assert!(
        (0.95..1.25).contains(&(straight / expected)),
        "{straight} instead of {expected}"
    );
    let root = 0.5_f64.sqrt();
    for direction in [[0.8, 0.6], [root, root], [0.6, -0.8]] {
        let [along, across] = plate(direction);
        assert!(
            (along / straight - 1.).abs() < 0.08,
            "{direction:?}: {along} instead of {straight}"
        );
        assert!(across.abs() < 0.03 * along.abs(), "{across} {along}");
    }
}

#[test]
fn tank_walls_follow_the_same_law() {
    // Water slides past the upper and lower wall between two slip walls. A
    // small block far from the walls stays out of its way.
    let force = |eddies: bool| {
        let water = MaterialProperties::new(RHO, RHO * NU).unwrap();
        let mut physics = Physics::default();
        physics.no_slip_walls.0[1] = [true; 2];
        let inflow = Inflow {
            liquid_fraction: 1.,
            temperature_kelvin: 293.15,
        };
        let speed = 1e5 * NU / (0.5 * H);
        physics.open_boundaries.0[0] = [
            Some(OpenFace::VelocityInlet {
                speed_m_s: speed,
                inflow,
            }),
            Some(OpenFace::Pressure {
                pressure_pa: 0.,
                inflow,
            }),
        ];
        let mut tank = MovingCutTank::new_with_fragmented_shell(
            grid(),
            MaterialPair::new(water, water),
            &[1.; 512],
            config(),
            physics,
            PressureBackend::Cpu,
            &box_mesh([3.9; 3], [4.1; 3]),
        )
        .unwrap();
        if eddies {
            tank.enable_large_eddies(0.5).unwrap();
        }
        tank.initialize_velocity(REST, |axis, _| if axis == Axis::X { speed } else { 0. })
            .unwrap();
        let step = tank.step(1e-3 * H / speed, REST, |_| false).unwrap();
        (speed, step.viscosity.domain_wall_force_n[1])
    };
    let (speed, sides) = force(true);
    let expected = RHO * friction_velocity(speed, 0.5 * H).powi(2) * (8. * H).powi(2);
    for side in sides {
        assert!(
            (side[0] / expected - 1.).abs() < 0.02,
            "{side:?} {expected}"
        );
    }
    let (speed, sides) = force(false);
    let linear = RHO * NU * speed / (0.5 * H) * (8. * H).powi(2);
    assert!(
        (sides[0][0] / linear - 1.).abs() < 0.02,
        "{sides:?} {linear}"
    );
}
