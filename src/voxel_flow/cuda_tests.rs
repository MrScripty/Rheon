//! Needs an NVIDIA GPU.
use super::tests::{MEMORY, around_sphere, laminar, sphere};
use super::*;

fn compare(grid: &FlowGrid, meshes: &[&CollisionMesh], settings: FlowSettings) {
    let mut host = VoxelFlow::new(grid, meshes, settings, MEMORY).unwrap();
    let mut device = VoxelFlow::new(grid, meshes, settings, MEMORY).unwrap();
    device.use_cuda().unwrap();
    for _ in 0..6 {
        let (a, b) = (host.step(1.).unwrap(), device.step(1.).unwrap());
        assert_eq!(a.iterations, b.iterations);
        assert!((a.dt_s / b.dt_s - 1.).abs() < 1e-9, "{a:?} {b:?}");
        assert!((a.net_inflow - b.net_inflow).abs() < 1e-3 * a.net_inflow + 1e-12);
    }
    device.fetch().unwrap();
    for (l, (a, b)) in host.levels.iter().zip(&device.levels).enumerate() {
        let n = a.patch.shape.n;
        let mut most = 0f64;
        for q in (0..a.p.len()).filter(|&q| a.inside(q)) {
            let speeds = (0..3).map(|d| (a.u[d][q] - b.u[d][q]).abs());
            most = speeds.fold(most, f64::max).max((a.p[q] - b.p[q]).abs());
        }
        assert!(most < 1e-6, "box {l} of {n:?}: {most}");
    }
    for (a, b) in host.loads().iter().zip(device.loads()) {
        for (a, b) in a.force_n().into_iter().zip(b.force_n()) {
            assert!((a - b).abs() < 1e-6, "{a} {b}");
        }
    }
}

#[test]
fn the_gpu_moves_a_laminar_flow_like_the_host() {
    compare(&around_sphere(16., 2), &[&sphere()], laminar(100.));
}

#[test]
fn the_gpu_moves_a_turbulent_flow_like_the_host() {
    let mut settings = laminar(1e5);
    settings.eddy_constant = 0.5;
    compare(&around_sphere(16., 2), &[&sphere()], settings);
}

#[test]
fn the_gpu_handles_bodies_through_the_ends_of_boxes() {
    let mut grid = around_sphere(8., 1);
    let front = [[-0.7, -0.2], [-0.6, 0.6], [-0.6, 0.6]];
    grid.refine(1, front).unwrap();
    compare(&grid, &[&sphere()], laminar(100.));
}

#[test]
fn the_gpu_turns_bodies_like_the_host() {
    let mut settings = laminar(100.);
    settings.turn = Some(FlowTurn {
        rate_rad_s: 2.,
        center_m: [0.1, 0.2],
    });
    compare(&around_sphere(16., 2), &[&sphere()], settings);
}
