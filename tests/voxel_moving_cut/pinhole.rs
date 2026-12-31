//! The corner of a box can leave a tiny opening in a voxel.
use super::*;

/// Water falls against a box that is turned about Z. The box cuts pockets off
/// with openings of a thousandth of a face.
#[test]
fn a_pinhole_does_not_set_the_step() {
    let n = 16;
    let h = 1. / 16.;
    let grid = GridGeometry::new([n; 3], [h; 3], [0.; 3]).unwrap();
    let cells = n as usize;
    let water = (0..grid.cell_len())
        .map(|i| {
            let [x, z] = [i % cells, i / (cells * cells)];
            f64::from(u8::from(2 * x < cells && 4 * z < 3 * cells))
        })
        .collect::<Vec<_>>();
    let half = [0.09, 0.2, 0.13].map(|x| x / H);
    let level = box_mesh(half.map(|x| -x), half);
    let (sin, cos) = 0.3_f64.sin_cos();
    let vertices = level
        .vertices()
        .iter()
        .map(|&[x, y, z]| [0.7 + cos * x - sin * y, 0.52 + sin * x + cos * y, 0.3 + z])
        .collect();
    let faces = level.triangles().to_vec();
    let mesh = CollisionMesh::new(vertices, faces, MeshPolicy::TwoSidedSurface).unwrap();
    let mut tank = MovingCutTank::new_with_fragmented_bodies(
        grid,
        MaterialPair::water_air(),
        &water,
        Config {
            gravity: [0., 0., -9.81],
            pressure: PressureSettings {
                relative_residual: 1e-9,
                absolute_residual: 1e-12,
                divergence_limit: 1e-5,
                max_iterations: 2000,
            },
            memory_limit: 1 << 28,
        },
        Physics::default(),
        PressureBackend::Multigrid,
        &[&mesh],
    )
    .unwrap();
    let mut steps = 0;
    let mut fastest = 0_f64;
    let mut request = 0.004;
    while tank.state().time() < 0.25 {
        let step = tank.step_up_to(request, |_| REST, |_| false).unwrap();
        request = step.next_dt(0.004);
        steps += 1;
        for opening in tank.fragment_apertures() {
            fastest = fastest.max(opening.velocity_m_s.abs());
        }
    }
    println!("{steps} steps, {fastest} m/s");
    // The water is 0.75 m deep at first. Its pressure can drive air at
    // sqrt(2 p / density) = 110 m/s, but not faster.
    assert!(fastest < 110., "{fastest}");
    assert!(steps < 120, "{steps}");
}
