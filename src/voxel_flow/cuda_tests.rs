//! Needs an NVIDIA GPU.
use super::surface_tests::{tank, water};
use super::tests::{MEMORY, around_sphere, laminar, sphere};
use super::*;

fn compare(grid: &FlowGrid, meshes: &[&CollisionMesh], settings: FlowSettings) {
    let new = || VoxelFlow::new(grid, meshes, settings, MEMORY).unwrap();
    same(new(), new(), 6);
}

fn same(mut host: VoxelFlow, mut device: VoxelFlow, steps: usize) {
    device.use_cuda().unwrap();
    for _ in 0..steps {
        let (a, b) = (host.step(1.).unwrap(), device.step(1.).unwrap());
        let wet = host.water.is_some();
        // Rounding may decide about the last iterations of a strict answer.
        assert!(wet || a.iterations == b.iterations, "{a:?} {b:?}");
        let close = if wet { 1e-7 } else { 1e-9 };
        assert!((a.dt_s / b.dt_s - 1.).abs() < close, "{a:?} {b:?}");
        let change = (a.net_inflow - b.net_inflow).abs();
        assert!(wet || change < 1e-3 * a.net_inflow + 1e-12);
    }
    device.fetch().unwrap();
    // Bodies that start to move at once need a high pressure.
    let pressures = host.levels.iter().flat_map(|f| &f.p);
    let largest = pressures.fold(1f64, |m, p| m.max(p.abs()));
    for (l, (a, b)) in host.levels.iter().zip(&device.levels).enumerate() {
        let n = a.patch.shape.n;
        let mut most = 0f64;
        for q in (0..a.p.len()).filter(|&q| a.inside(q)) {
            let speeds = (0..3).map(|d| (a.u[d][q] - b.u[d][q]).abs());
            most = speeds.fold(most, f64::max);
            most = most.max((a.p[q] - b.p[q]).abs() / largest);
        }
        assert!(most < 1e-6, "box {l} of {n:?}: {most}");
    }
    for (a, b) in host.surfaces().iter().zip(device.surfaces()) {
        let change = a.f.iter().zip(&b.f).map(|(a, b)| (a - b).abs());
        let most = change.fold(0., f64::max);
        assert!(most < 1e-6, "{most}");
    }
    for (a, b) in host.loads().iter().zip(device.loads()) {
        for (a, b) in a.force_n().into_iter().zip(b.force_n()) {
            assert!((a - b).abs() < 1e-6 * a.abs().max(1.), "{a} {b}");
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

#[test]
fn the_gpu_moves_water_past_a_body_like_the_host() {
    let mut grid = tank([4., 3., 3.], 0.125);
    grid.ends[0] = [FlowEnd::Inlet, FlowEnd::Outlet];
    grid.refine(0, [[-0.7, 0.9], [-0.7, 0.7], [-0.7, 0.7]])
        .unwrap();
    let mut settings = water(0.13);
    settings.eddy_constant = 0.5;
    settings.tolerance = 1e-10;
    let new = || VoxelFlow::new(&grid, &[&sphere()], settings, MEMORY).unwrap();
    same(new(), new(), 20);
}

#[test]
fn the_gpu_splashes_water_like_the_host() {
    let mut grid = tank([2.; 3], 0.125);
    grid.refine(0, [[-0.7, 0.7]; 3]).unwrap();
    let mut settings = water(-1.);
    settings.tolerance = 1e-9;
    let new = || {
        let mut flow = VoxelFlow::new(&grid, &[&sphere()], settings, MEMORY).unwrap();
        flow.fill(|[x, y, z]| x.abs().max(y.abs()) < 0.4 && z > 0.55 && z < 0.9)
            .unwrap();
        flow
    };
    same(new(), new(), 20);
}

#[test]
fn the_gpu_moves_bodies_like_the_host() {
    let mut grid = around_sphere(8., 1);
    grid.ends = [[FlowEnd::Slip; 2]; 3];
    // The first body crosses the end of a box and turns. The second one only
    // turns, next to a fixed one.
    let (low, high) = ([-0.25, 0.75], [-0.75, 0.75]);
    grid.refine(1, [low, high, high]).unwrap();
    let mesh = sphere();
    let run = || {
        let (free, fixed) = ([&mesh, &mesh], [&mesh]);
        let mut flow = VoxelFlow::with_moving(&grid, &fixed, &free, laminar(50.), MEMORY).unwrap();
        for (body, x) in [(1, [1.35, 0.1, 0.2]), (2, [0., 1.2, 0.])] {
            let pose = FlowPose {
                place_m: x,
                ..FlowPose::default()
            };
            flow.set_pose(body, pose).unwrap();
        }
        let first = FlowMotion {
            velocity_m_s: [-1., 0.2, 0.],
            spin_rad_s: [0.5, 1., -0.3],
        };
        let second = FlowMotion {
            spin_rad_s: [0., 0., 2.],
            ..FlowMotion::default()
        };
        flow.set_motion(1, first).unwrap();
        flow.set_motion(2, second).unwrap();
        flow
    };
    same(run(), run(), 12);
}

#[test]
fn the_gpu_moves_bodies_in_water_like_the_host() {
    // One sphere goes into the water through the end of a box and turns. The
    // other one leaves the water next to a fixed one.
    let mut grid = tank([4., 2., 2.], 0.125);
    grid.refine(0, [[-1.25, 1.5], [-0.75, 0.75], [-0.5, 0.75]])
        .unwrap();
    let mut settings = water(0.13);
    settings.eddy_constant = 0.5;
    settings.tolerance = 1e-9;
    let mesh = sphere();
    let run = || {
        let free = [&mesh, &mesh];
        let mut flow = VoxelFlow::with_moving(&grid, &[&mesh], &free, settings, MEMORY).unwrap();
        let places = [[-1.27, 0.1, 0.5], [1.2, 0., -0.2]];
        let speeds = [[0.1, 0.2, -1.], [0., 0., 0.8]];
        for (k, (place_m, velocity_m_s)) in places.into_iter().zip(speeds).enumerate() {
            let pose = FlowPose {
                place_m,
                ..FlowPose::default()
            };
            flow.set_pose(1 + k, pose).unwrap();
            let motion = FlowMotion {
                velocity_m_s,
                spin_rad_s: [0.5, 1., -0.3],
            };
            flow.set_motion(1 + k, motion).unwrap();
        }
        flow
    };
    same(run(), run(), 20);
}

#[test]
fn the_gpu_lifts_a_wet_deck_through_the_end_of_a_box_like_the_host() {
    let mut settings = water(-1.);
    settings.eddy_constant = 0.5;
    settings.tolerance = 1e-9;
    let new = || super::moving_tests::wet_deck(settings);
    same(new(), new(), 20);
}

#[test]
fn the_gpu_lets_bodies_float_like_the_host() {
    // A light sphere that turns in the surface, through the end of a box. A
    // heavy one only sinks, and its other speeds are given.
    let mut grid = tank([4., 2., 2.], 0.125);
    grid.refine(0, [[-1.25, 1.5], [-0.75, 0.75], [-0.5, 0.75]])
        .unwrap();
    let mut settings = water(0.13);
    settings.eddy_constant = 0.5;
    settings.tolerance = 1e-9;
    let mesh = sphere();
    let run = || {
        let free = [&mesh, &mesh];
        let mut flow = VoxelFlow::with_moving(&grid, &[], &free, settings, MEMORY).unwrap();
        for (k, place_m) in [[-1.27, 0.1, 0.5], [1.2, 0., -0.2]].into_iter().enumerate() {
            let pose = FlowPose {
                place_m,
                ..FlowPose::default()
            };
            flow.set_pose(k, pose).unwrap();
        }
        let motion = FlowMotion {
            velocity_m_s: [0.3, 0., 0.],
            spin_rad_s: [0., 1., 0.],
        };
        flow.set_motion(1, motion).unwrap();
        let mut light = FlowMass::solid(&mesh, 200.);
        light.center_m[0] += 0.1;
        flow.release(0, light).unwrap();
        flow.push(0, [20., 0., 0.], [0., 0., 10.]).unwrap();
        let mut heavy = FlowMass::solid(&mesh, 2000.);
        heavy.free = [false, false, true, false, false, false];
        flow.release(1, heavy).unwrap();
        flow
    };
    same(run(), run(), 20);
}

#[test]
fn the_gpu_keeps_up_a_sea_like_the_host() {
    let mut grid = tank([4., 2., 2.], 0.125);
    grid.refine(0, [[-0.7, 0.7]; 3]).unwrap();
    let wave = |heading_rad, length_m| FlowWave {
        amplitude_m: 0.05,
        length_m,
        heading_rad,
        phase_rad: 0.3,
    };
    let sea = FlowSea {
        waves: vec![wave(0.2, 2.), wave(-0.5, 1.3)],
        zones_m: [[1.5, 1.], [0.5, 0.]],
    };
    let mut settings = water(0.);
    settings.tolerance = 1e-10;
    for stream in [false, true] {
        if stream {
            grid.ends[0] = [FlowEnd::Inlet, FlowEnd::Outlet];
        }
        let alone = || {
            let mut flow = VoxelFlow::new(&grid, &[], settings, MEMORY).unwrap();
            flow.set_sea(&sea).unwrap();
            flow
        };
        same(alone(), alone(), 6);
        let mesh = sphere();
        let new = || {
            let mut flow = VoxelFlow::with_moving(&grid, &[], &[&mesh], settings, MEMORY).unwrap();
            flow.set_sea(&sea).unwrap();
            flow.release(0, FlowMass::solid(&mesh, 500.)).unwrap();
            flow
        };
        same(new(), new(), 6);
    }
}
