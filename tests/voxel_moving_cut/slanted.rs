//! A slab that slides along itself through closed walls at an angle.
use super::*;
use rheon::voxel_material::{CrossingBodies, MaterialProperties};

/// Largest speed of still water without friction after some steps above a
/// slab whose surface contains `along` and `side` and has the normal `up`.
fn disturbance(up: [f64; 3], along: [f64; 3], side: [f64; 3], velocity: [f64; 3]) -> f64 {
    let vertices = (0..8)
        .map(|i| {
            let pick = |bit: usize, pair: [f64; 2]| pair[i >> bit & 1];
            let [a, b, c] = [
                pick(0, [-14., 14.]),
                pick(1, [-14., 0.13]),
                pick(2, [-14., 14.]),
            ];
            std::array::from_fn(|d| (4. + a * along[d] + b * up[d] + c * side[d]) * H)
        })
        .collect::<Vec<_>>();
    // The sides of a box from its first to its last corner.
    let triangles = box_mesh([0.; 3], [1.; 3]).triangles().to_vec();
    let slab = CollisionMesh::new(vertices, triangles, MeshPolicy::ConvexSolid).unwrap();
    let water = MaterialProperties::new(1000., 0.).unwrap();
    let mut tank = MovingCutTank::new_with_crossing_bodies(
        grid(),
        MaterialPair::new(water, water),
        &[1.; 512],
        config(),
        Physics::default(),
        PressureBackend::Cpu,
        CrossingBodies {
            meshes: &[&slab],
            crossed: [[true; 2]; 3],
        },
    )
    .unwrap();
    let mut wall = RigidWallVelocity {
        translation_m_s: velocity,
        ..REST
    };
    for _ in 0..3 {
        let step = tank.step(0.02, wall, |_| false).unwrap();
        wall = wall_after(wall, step.dt);
    }
    AXES.into_iter()
        .flat_map(|axis| {
            let state = tank.state();
            let open = state.cut_cell_geometry().unwrap().open_areas(axis);
            let speeds = state.velocity(axis).iter().zip(open);
            speeds.filter(|(_, a)| **a > 0.).map(|(v, _)| v.abs())
        })
        .fold(0., f64::max)
}

fn wall_after(mut wall: RigidWallVelocity, dt: f64) -> RigidWallVelocity {
    for (pivot, speed) in wall.pivot_m.iter_mut().zip(wall.translation_m_s) {
        *pivot += dt * speed;
    }
    wall
}

#[test]
fn a_slab_sliding_through_closed_walls_leaves_water_at_rest() {
    let up = [0.6, 0.8, 0.];
    let along = [0.8, -0.6, 0.];
    let side = [0., 0., 1.];
    for turn in 0..3 {
        let turned = |v: [f64; 3]| std::array::from_fn(|d| v[(d + turn) % 3]);
        let [up, along, side] = [up, along, side].map(turned);
        for [a, b] in [[1., 0.], [-1., 0.], [0.6, 0.8]] {
            let velocity = std::array::from_fn(|d| a * along[d] + b * side[d]);
            let speed = disturbance(up, along, side, velocity);
            assert!(speed < 1e-7, "{up:?} {velocity:?}: {speed}");
        }
    }
}
