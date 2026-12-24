//! Edges close to a grid plane, and steps just above a stability limit.
use super::*;

fn water() -> f64 {
    512. * H.powi(3)
}

#[test]
fn an_edge_can_slide_along_a_grid_plane() {
    // The upper right edge of this triangular prism lies at x = 6 H, a grid
    // plane. The fluid above and below it meets only in the next voxel.
    let ring = [[2.3, 4.2], [6., 6.1], [2.3, 6.1]];
    let vertices = [1.3, 6.7]
        .iter()
        .flat_map(|&z| ring.map(|[x, y]| [x * H, y * H, z * H]))
        .collect();
    let mut faces = vec![[0, 2, 1], [3, 4, 5]];
    for (a, b) in [(0, 1), (1, 2), (2, 0)] {
        faces.extend([[a, b, b + 3], [a, b + 3, a + 3]]);
    }
    let mesh = CollisionMesh::new(vertices, faces, MeshPolicy::TwoSidedSurface).unwrap();
    let mut settings = config();
    settings.memory_limit = 1 << 30;
    let mut tank = MovingCutTank::new_with_fragmented_bodies(
        grid(),
        MaterialPair::water_air(),
        &[1.; 512],
        settings,
        Physics::default(),
        PressureBackend::Multigrid,
        &[&mesh],
    )
    .unwrap();
    let motion = RigidWallVelocity {
        translation_m_s: [0., -0.1, 0.],
        ..REST
    };
    let solid = 0.5 * 3.7 * 1.9 * 5.4 * H.powi(3);
    for _ in 0..20 {
        // A tenth of a voxel.
        let step = tank.step_up_to(H, |_| motion, |_| false).unwrap();
        assert_eq!(step.retries, 0);
        let [wet, _] = step.transport.phase_volumes;
        assert!((wet - (water() - solid)).abs() < 1e-12);
    }
}

#[test]
fn a_step_just_above_the_limit_is_shortened_only_a_little() {
    let body = cut([2.3; 3], [4.6; 3]);
    let initial = [1.; 512];
    let mut tank = setup(
        &body,
        &initial,
        Physics::default(),
        config(),
        PressureBackend::Multigrid,
    );
    // The body may travel half a voxel.
    let motion = RigidWallVelocity {
        translation_m_s: [0.01, 0., 0.],
        ..REST
    };
    let limit = 0.5 * H / 0.01;
    let step = tank
        .step_up_to(1.01 * limit, |_| motion, |_| false)
        .unwrap();
    assert!(
        step.dt < limit && step.dt > 0.7 * limit,
        "{}",
        step.dt / limit
    );
}
