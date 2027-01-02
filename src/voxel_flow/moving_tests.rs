use super::{tests::sphere, *};
use std::f64::consts::PI;

const MEMORY: usize = 1 << 30;

/// Closed tank with boxes of ever smaller cubes along the way of the body.
fn tank(way: f64) -> FlowGrid {
    let side = 16;
    let mut grid = FlowGrid {
        origin_m: [-4. - way, -4., -4.],
        spacing_m: 0.5,
        counts: [side + (2. * way) as usize, side, side],
        boxes: Vec::new(),
        ends: [[FlowEnd::Slip; 2]; 3],
    };
    let mut parent = 0;
    for m in [2., 1.25, 0.8] {
        let region = [[-m - way, m], [-m, m], [-m, m]];
        parent = grid.refine(parent, region).unwrap();
    }
    grid
}

/// Time, force along X and moment about X through the middle of the sphere.
/// `motion` gets the time after each step.
fn run(grid: &FlowGrid, nu: f64, end: f64, motion: impl Fn(f64) -> FlowMotion) -> Vec<[f64; 3]> {
    let settings = FlowSettings::new(1., 1., nu);
    let mut flow = VoxelFlow::with_moving(grid, &[], &[&sphere()], settings, MEMORY).unwrap();
    let mut all = Vec::new();
    while flow.time_s() < end - 1e-9 {
        let longest = (end - flow.time_s()).min(1. / 32.);
        let time = flow.time_s() + longest;
        flow.set_motion(0, motion(time)).unwrap();
        let step = flow.step(longest).unwrap();
        assert!(step.net_inflow < 1e-3, "{step:?}");
        let load = flow.loads()[0];
        let moment = load.moment_nm(flow.pose(0).unwrap().place_m);
        let [x, y, z] = load.force_n();
        assert!(y.abs().max(z.abs()) < 0.02, "{y} {z}");
        all.push([step.time_s, x, moment[0]]);
    }
    all
}

/// Mean after a time and the largest distance from it.
fn mean(all: &[[f64; 3]], from: f64) -> (f64, f64) {
    let late: Vec<f64> = all.iter().filter(|s| s[0] > from).map(|s| s[1]).collect();
    let mean = late.iter().sum::<f64>() / late.len() as f64;
    let most = late.iter().map(|v| (v - mean).abs()).fold(0., f64::max);
    (mean, most)
}

fn along(speed: f64) -> FlowMotion {
    FlowMotion {
        velocity_m_s: [-speed, 0., 0.],
        ..FlowMotion::default()
    }
}

/// Force on a sphere that keeps still in a stream.
fn held(nu: f64, end: f64, moving: bool) -> f64 {
    let mut grid = tank(1.);
    grid.ends[0] = [FlowEnd::Inlet, FlowEnd::Outlet];
    let settings = FlowSettings::new(1., 1., nu);
    let (mesh, body) = (sphere(), sphere());
    let (fixed, free): (&[_], &[_]) = if moving {
        (&[], &[&mesh])
    } else {
        (&[&body], &[])
    };
    let mut flow = VoxelFlow::with_moving(&grid, fixed, free, settings, MEMORY).unwrap();
    while flow.time_s() < end {
        flow.step(end - flow.time_s()).unwrap();
    }
    flow.loads()[0].force_n()[0]
}

#[test]
fn a_moving_sphere_has_the_drag_of_one_in_a_stream() {
    let (nu, end) = (0.05, 1.);
    let [fixed, resting] = [false, true].map(|moving| held(nu, end, moving));
    assert!((resting / fixed - 1.).abs() < 0.01, "{resting} {fixed}");
    let (moved, most) = mean(&run(&tank(1.), nu, end, |_| along(1.)), 0.9);
    assert!((moved / fixed - 1.).abs() < 0.03, "{moved} for {fixed}");
    assert!(most < 0.03 * fixed, "{most}");
}

#[test]
fn a_sphere_that_speeds_up_takes_half_of_its_volume_of_fluid_along() {
    let (mean, most) = mean(&run(&tank(1.), 0., 0.5, along), 0.);
    let half = PI / 12.;
    assert!((mean / half - 1.).abs() < 0.03, "{mean} for {half}");
    assert!(most < 0.1 * half, "{most}");
}

#[test]
fn a_moving_sphere_passes_the_end_of_a_box() {
    let whole = tank(1.);
    let mut part = whole.clone();
    // The smallest cubes end in the middle of the way.
    part.boxes[2].low[0] += 8;
    assert!(part.cell_count() < whole.cell_count());
    let [(a, _), (b, most)] =
        [&whole, &part].map(|grid| mean(&run(grid, 0.05, 1., |_| along(1.)), 0.6));
    // Larger cubes find less drag.
    assert!((0.88..1.).contains(&(b / a)), "{b} for {a}");
    assert!(most < 0.15 * a, "{most}");
}

#[test]
fn a_spinning_sphere_needs_the_moment_of_slow_flow() {
    let spin = |_| FlowMotion {
        spin_rad_s: [1., 0., 0.],
        ..FlowMotion::default()
    };
    // The Reynolds number with the radius is 1, and the time is long enough
    // for most of the steady moment. The wall law looks up to three cubes
    // away, where the speed has already curved. So the moment is low.
    let all = run(&tank(0.), 0.25, 0.5, spin);
    let moment = all[all.len() - 1][2];
    let (radius, grown) = (0.5f64, 1.09);
    let slow = -8. * PI * 0.25 * radius.powi(3) * grown;
    assert!((0.82..1.).contains(&(moment / slow)), "{moment} for {slow}");
}

#[test]
fn a_pose_turns_about_its_origin() {
    let motion = FlowMotion {
        velocity_m_s: [1., 0., 0.],
        spin_rad_s: [0., 0., PI],
    };
    let mut pose = FlowPose::default();
    for _ in 0..50 {
        pose = pose.after(&motion, 0.01);
    }
    let [x, y, z] = pose.place_of([2., 0., 3.]);
    assert!((x - 0.5).abs() < 1e-12 && (y - 2.).abs() < 1e-12 && z == 3.);
    assert!(pose.valid());
}

/// A tank with water up to zero and a box around its middle.
fn pool() -> FlowGrid {
    let mut grid = super::surface_tests::tank([3.; 3], 0.125);
    grid.refine(0, [[-0.75, 0.75], [-0.75, 0.75], [-1., 1.]])
        .unwrap();
    grid
}

#[test]
fn a_sphere_dips_into_water_without_loss() {
    let settings = super::surface_tests::water(0.);
    let mut flow = VoxelFlow::with_moving(&pool(), &[], &[&sphere()], settings, MEMORY).unwrap();
    let pose = FlowPose {
        place_m: [0.01, 0.02, 0.6],
        ..FlowPose::default()
    };
    flow.set_pose(0, pose).unwrap();
    let before = flow.water_m3();
    let (way, end) = (0.6, 1.5);
    while flow.time_s() < end {
        let longest = (end - flow.time_s()).min(0.02);
        let phase = PI * (flow.time_s() + longest) / end;
        let down = -0.5 * way * PI / end * phase.sin();
        let motion = FlowMotion {
            velocity_m_s: [0., 0., down],
            ..FlowMotion::default()
        };
        flow.set_motion(0, motion).unwrap();
        flow.step(longest).unwrap();
    }
    let lost = flow.water_m3() / before - 1.;
    assert!(lost.abs() < 1e-7, "{lost}");
    // Afterwards it rests. The mean force carries the water that it displaces,
    // which has raised the level.
    flow.set_motion(0, FlowMotion::default()).unwrap();
    flow.step(1e-3).unwrap();
    let (start, mut sum) = (flow.time_s(), 0.);
    while flow.time_s() < start + 4. {
        let step = flow.step(0.02).unwrap();
        sum += step.dt_s * flow.loads()[0].force_n()[2];
    }
    let mean = sum / (flow.time_s() - start);
    // Half of the sphere and the raised level, which solve
    // 9 rise = volume(rise) for a tank of 9 m².
    let expected = 1000. * 9.81 * 0.2868;
    assert!((mean / expected - 1.).abs() < 0.04, "{mean} for {expected}");
}

#[test]
fn nearly_closed_cells_at_the_end_of_a_box_stay_calm() {
    // The sphere passes the upper end of the box in small steps.
    let mut grid = super::surface_tests::tank([3.; 3], 0.125);
    grid.refine(0, [[-0.75, 0.75], [-0.75, 0.75], [-1., 1.]])
        .unwrap();
    let set = super::tests::laminar(100.);
    let mut flow = VoxelFlow::with_moving(&grid, &[], &[&sphere()], set, MEMORY).unwrap();
    let down = FlowMotion {
        velocity_m_s: [0., 0., -1.],
        ..FlowMotion::default()
    };
    for k in 0..30 {
        let pose = FlowPose {
            place_m: [0.01, 0.02, 0.6 - 0.002 * k as f64],
            ..FlowPose::default()
        };
        flow.set_pose(0, pose).unwrap();
        flow.set_motion(0, down).unwrap();
        flow.step(1e-3).unwrap();
        let all = flow.levels.iter().flat_map(|f| f.u.iter().flatten());
        let most = all.fold(0f64, |m, v| m.max(v.abs()));
        assert!(most < 1.05, "{k}: {most}");
    }
}

/// Block from -0.5 up to `top`.
pub(super) fn block(top: f64) -> CollisionMesh {
    let points = [0, 1, 2, 3, 4, 5, 6, 7].map(|k| {
        let at = |bit: usize, low: f64, high: f64| if k >> bit & 1 == 0 { low } else { high };
        [at(0, -0.42, 0.42), at(1, -0.43, 0.43), at(2, -0.5, top)]
    });
    let faces = [
        [0, 2, 1],
        [1, 2, 3],
        [4, 5, 6],
        [5, 7, 6],
        [0, 1, 4],
        [1, 5, 4],
        [2, 6, 3],
        [3, 6, 7],
        [0, 4, 2],
        [2, 4, 6],
        [1, 3, 5],
        [3, 7, 5],
    ];
    let policy = crate::MeshPolicy::TwoSidedSurface;
    CollisionMesh::new(points.to_vec(), faces.to_vec(), policy).unwrap()
}

/// A block that rises with water on its deck, which has passed the end of a box.
pub(super) fn wet_deck(settings: FlowSettings) -> VoxelFlow {
    let mut grid = super::surface_tests::tank([2.; 3], 0.125);
    grid.refine(0, [[-0.75, 0.75], [-0.75, 0.75], [-0.75, 0.5]])
        .unwrap();
    let block = block(0.52);
    let mut flow = VoxelFlow::with_moving(&grid, &[], &[&block], settings, MEMORY).unwrap();
    let on_deck = |[x, y, z]: [f64; 3]| x.abs().max(y.abs()) < 0.42 && z > 0.52 && z < 0.7;
    flow.fill(on_deck).unwrap();
    let up = FlowMotion {
        velocity_m_s: [0., 0., 0.5],
        ..FlowMotion::default()
    };
    flow.set_motion(0, up).unwrap();
    flow
}

#[test]
fn jets_at_the_end_of_a_box_widen_before_they_move_water() {
    // Air leaves through the gap beside the deck at 100 m/s. In the larger cubes
    // it mixes with what rises with the deck at 0.5 m/s.
    let mut flow = wet_deck(super::surface_tests::water(-1.));
    flow.step(1e-3).unwrap();
    let joints: Vec<_> = flow.levels[1]
        .joints
        .iter()
        .map(|j| (j.axis, j.outer))
        .collect();
    let above = flow.levels[0].patch.shape.stride[2];
    for &(d, q) in joints.iter().filter(|j| j.0 == 2) {
        flow.levels[0].u[d][q] = 100.;
    }
    let before = flow.levels[0].flow.clone();
    flow.widen();
    assert!(before == flow.levels[0].flow);
    let f = &flow.levels[0];
    let mut gaps = 0;
    for &(d, q) in joints.iter().filter(|j| j.0 == 2) {
        let [open, wide] = [q, q + above].map(|q| f.open[d][q]);
        // The lower end of the box lies under the block and stays open.
        let expected = if open < wide {
            0.5 + 99.5 * open / wide
        } else {
            100.
        };
        assert!(
            (f.u[d][q] - expected).abs() < 1e-9,
            "{} {expected}",
            f.u[d][q]
        );
        gaps += usize::from(open > 0. && open < 0.9 * wide);
    }
    assert!(gaps > 10, "{gaps}");
}

#[test]
fn thin_slices_at_the_end_of_a_box_solve_fast() {
    // The top of the block lies just below that of the small cubes, which
    // leaves slices of 1% of them over it.
    let mut grid = super::surface_tests::tank([3.; 3], 0.125);
    grid.refine(0, [[-0.75, 0.75], [-0.75, 0.75], [-1., 0.5]])
        .unwrap();
    let h = 0.0625;
    let top = 0.5 - 0.01 * h;
    let block = block(top);
    let set = super::tests::laminar(100.);
    let mut flow = VoxelFlow::with_moving(&grid, &[], &[&block], set, MEMORY).unwrap();
    let along = FlowMotion {
        velocity_m_s: [1., 0., 0.],
        ..FlowMotion::default()
    };
    for k in 0..5 {
        flow.set_motion(0, along).unwrap();
        let step = flow.step(1e-3).unwrap();
        let most = *step.iterations.iter().max().unwrap();
        assert!(most <= 8, "{k}: {most}");
    }
}

/// Open box with walls of 2.4 cubes of a 16th. Its middle is the origin.
fn cup() -> CollisionMesh {
    const WALL: f64 = 0.15;
    // Corners of four squares: outside below and above, inside above and below.
    let rings = [
        [0.5, -0.5],
        [0.5, 0.5],
        [0.5 - WALL, 0.5],
        [0.5 - WALL, WALL - 0.5],
    ];
    let square = [[-1., -1.], [1., -1.], [1., 1.], [-1., 1.]];
    let points = rings
        .iter()
        .flat_map(|[r, z]| square.map(|[x, y]| [r * x, r * y, *z]));
    let mut faces = vec![[0, 2, 1], [0, 3, 2], [12, 13, 14], [12, 14, 15]];
    for ring in 0..3 {
        for k in 0..4 {
            let [a, b] = [k, (k + 1) % 4].map(|k| 4 * ring + k);
            faces.extend([[a, b, b + 4], [a, b + 4, a + 4]]);
        }
    }
    CollisionMesh::new(points.collect(), faces, crate::MeshPolicy::TwoSidedSurface).unwrap()
}

#[test]
fn a_cup_that_swings_keeps_its_water() {
    let h = 1. / 16.;
    let grid = super::surface_tests::tank([2.; 3], h);
    let settings = super::surface_tests::water(-2.);
    let mut flow = VoxelFlow::with_moving(&grid, &[], &[&cup()], settings, MEMORY).unwrap();
    let inside = |x: [f64; 3]| x[0].abs().max(x[1].abs()) < 0.42 && x[2] > -0.42;
    flow.fill(|x| inside(x) && x[2] < 0.).unwrap();
    let before = flow.water_m3();
    let end = 2.;
    while flow.time_s() < end {
        let longest = (end - flow.time_s()).min(0.01);
        // Half a radian to one side and back, while it goes up and down.
        let phase = PI * (flow.time_s() + longest) / end;
        let rate = 0.25 * PI * (2. * phase).sin();
        let motion = FlowMotion {
            velocity_m_s: [0.3 * rate, 0., 0.3 * rate],
            spin_rad_s: [0., rate, 0.],
        };
        flow.set_motion(0, motion).unwrap();
        flow.step(longest).unwrap();
    }
    let lost = flow.water_m3() / before - 1.;
    assert!(lost.abs() < 1e-7, "{lost}");
    let place = flow.pose(0).unwrap();
    assert!(place.turn[0][2].abs() < 1e-2, "{place:?}");
    // Nothing has come through the walls.
    let mut out = 0.;
    for q in 0..32usize.pow(3) {
        let x = [q % 32, q / 32 % 32, q / 1024].map(|i| (i as f64 + 0.5) * h - 1.);
        let (water, open) = (flow.water_at(x).unwrap(), flow.open_at(x).unwrap());
        if !inside(x) {
            out += water * open * h.powi(3);
        }
    }
    assert!(out < 1e-3 * before, "{out} of {before}");
}
