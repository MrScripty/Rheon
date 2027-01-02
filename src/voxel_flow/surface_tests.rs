use super::tests::{MEMORY, sphere};
use super::*;

/// A closed tank around the origin with water up to z = 0.
pub(super) fn tank(size: [f64; 3], h: f64) -> FlowGrid {
    FlowGrid {
        origin_m: size.map(|v| -0.5 * v),
        spacing_m: h,
        counts: size.map(|v| (v / h).round() as usize),
        boxes: Vec::new(),
        ends: [[FlowEnd::Slip; 2]; 3],
    }
}

pub(super) fn water(level_m: f64) -> FlowSettings {
    FlowSettings {
        surface: Some(FlowSurface::new(level_m)),
        ..FlowSettings::new(1., 1000., 1e-6)
    }
}

fn fastest(flow: &VoxelFlow) -> f64 {
    let speeds = flow.levels.iter().flat_map(|f| f.flow.iter().flatten());
    speeds.fold(0., |m, v| m.max(v.abs()))
}

#[test]
fn still_water_carries_a_body_at_the_surface() {
    // The sphere passes through the surface and the surface through a box.
    let mut grid = tank([3.; 3], 0.125);
    grid.refine(0, [[-0.7, 0.7]; 3]).unwrap();
    let level = 0.13;
    let mesh = sphere();
    let mut flow = VoxelFlow::new(&grid, &[&mesh], water(level), MEMORY).unwrap();
    let before = flow.water_m3();
    for _ in 0..10 {
        flow.step(1.).unwrap();
    }
    assert!(fastest(&flow) < 1e-6, "{}", fastest(&flow));
    assert!((flow.water_m3() / before - 1.).abs() < 1e-12);
    // Volume of the cap below the level.
    let d = 0.5 + level;
    let cap = std::f64::consts::PI * d * d * (1.5 - d) / 3.;
    let [x, y, z] = flow.loads()[0].force_n();
    let expected = 1000. * 9.81 * cap;
    assert!((z / expected - 1.).abs() < 0.04, "{z} for {expected}");
    assert!(x.abs().max(y.abs()) < 1e-3 * expected);
}

/// Time of the second zero of the height at the low end, which is three
/// quarters of a period after the start.
fn wave_period(h: f64, refined: bool) -> f64 {
    let mut grid = tank([1., 4. * h, 1.], h);
    if refined {
        grid.refine(0, [[-0.2, 0.2], [-1., 1.], [-0.25, 0.25]])
            .unwrap();
    }
    let mut flow = VoxelFlow::new(&grid, &[], water(0.), MEMORY).unwrap();
    let k = std::f64::consts::PI;
    flow.fill(|[x, _, z]| z <= 0.02 * (k * (x + 0.5)).cos())
        .unwrap();
    let before = flow.water_m3();
    let height = |flow: &VoxelFlow| {
        let n = flow.levels[0].patch.shape.n[2];
        let cell = |k: usize| [-0.5 + 0.5 * h, 0., -0.5 + (k as f64 + 0.5) * h];
        (0..n)
            .map(|k| flow.water_at(cell(k)).unwrap() * h)
            .sum::<f64>()
            - 0.5
    };
    let (mut last, mut zeros) = ([0., height(&flow)], Vec::new());
    while zeros.len() < 2 {
        flow.step(1.).unwrap();
        let now = [flow.time_s(), height(&flow)];
        if now[1] * last[1] < 0. {
            zeros.push(last[0] + (now[0] - last[0]) * last[1] / (last[1] - now[1]));
        }
        last = now;
        assert!(now[0] < 3.);
    }
    assert!((flow.water_m3() / before - 1.).abs() < 1e-6);
    zeros[1] / 0.75
}

#[test]
fn a_standing_wave_has_the_period_of_linear_theory() {
    let k = std::f64::consts::PI;
    let exact = std::f64::consts::TAU / (9.81 * k * (0.5 * k).tanh()).sqrt();
    for refined in [false, true] {
        let period = wave_period(1. / 32., refined);
        assert!((period / exact - 1.).abs() < 0.03, "{period} for {exact}");
    }
}

#[test]
fn a_stream_with_a_level_passes_all_boxes_unchanged() {
    let mut grid = tank([4., 2., 2.], 0.125);
    grid.ends[0] = [FlowEnd::Inlet, FlowEnd::Outlet];
    let finer = grid
        .refine(0, [[-0.7, 0.7], [-0.5, 0.5], [-0.4, 0.4]])
        .unwrap();
    grid.refine(finer, [[-0.3, 0.3], [-0.3, 0.3], [-0.2, 0.2]])
        .unwrap();
    let mut flow = VoxelFlow::new(&grid, &[], water(0.03), MEMORY).unwrap();
    let before = flow.water_m3();
    for _ in 0..20 {
        flow.step(1.).unwrap();
    }
    for f in &flow.levels {
        let s = f.patch.shape;
        for k in 0..s.n[2] {
            for i in 0..s.n[0] {
                let q = s.cell([i, s.n[1] / 2, k]);
                let u = [f.u[0][q] - 1., f.u[1][q], f.u[2][q]];
                assert!(u.iter().all(|u| u.abs() < 1e-5), "{i} {k}: {u:?}");
            }
        }
    }
    assert!((flow.water_m3() / before - 1.).abs() < 1e-5);
}

#[test]
fn water_falls_around_a_body_without_loss() {
    // A block of water drops on a sphere and splashes over it.
    let mut grid = tank([2.; 3], 0.125);
    grid.refine(0, [[-0.7, 0.7]; 3]).unwrap();
    let mesh = sphere();
    let mut flow = VoxelFlow::new(&grid, &[&mesh], water(-1.), MEMORY).unwrap();
    flow.fill(|[x, y, z]| x.abs().max(y.abs()) < 0.4 && z > 0.55 && z < 0.9)
        .unwrap();
    let before = flow.water_m3();
    while flow.time_s() < 0.6 {
        flow.step(1.).unwrap();
    }
    assert!(
        (flow.water_m3() / before - 1.).abs() < 1e-4,
        "{before} {}",
        flow.water_m3()
    );
    for (f, w) in flow.levels.iter().zip(flow.surfaces()) {
        for (q, v) in
            w.f.iter()
                .enumerate()
                .filter(|(q, _)| w.room[*q] > 0. && f.volume[*q] > 0.)
        {
            assert!((-1e-4..1. + 1e-4).contains(v), "{q}: {v}");
        }
    }
}

#[test]
fn tiny_differences_stay_tiny_in_a_stream_around_a_body() {
    let mut grid = tank([4., 3., 3.], 0.125);
    grid.ends[0] = [FlowEnd::Inlet, FlowEnd::Outlet];
    grid.refine(0, [[-0.7, 0.9], [-0.7, 0.7], [-0.7, 0.7]])
        .unwrap();
    let mut settings = water(0.13);
    settings.tolerance = 1e-10;
    let new = || VoxelFlow::new(&grid, &[&sphere()], settings, MEMORY).unwrap();
    let (mut flow, mut other) = (new(), new());
    let speeds = other.levels.iter_mut().flat_map(|f| &mut f.u);
    for (q, u) in speeds.flatten().enumerate() {
        *u += 1e-9 * ((q * 7919 % 101) as f64 / 50. - 1.);
    }
    for _ in 0..25 {
        flow.step(1.).unwrap();
        other.step(1.).unwrap();
    }
    for (f, g) in flow.levels.iter().zip(&other.levels) {
        let pairs = f.u.iter().flatten().zip(g.u.iter().flatten());
        let most = pairs.fold(0f64, |m, (a, b)| m.max((a - b).abs()));
        assert!(most < 1e-7, "{most}");
    }
}

#[test]
fn steps_that_swing_with_a_wave_leave_its_height() {
    // A standing wave has its largest speeds twice in a period, and then the
    // usual steps are shortest. This must not feed or damp the wave.
    let (length, h) = (1., 1. / 32.);
    let grid = tank([length, 4. * h, 1.], h);
    let number = std::f64::consts::PI / length;
    let rate = (9.81 * number * (number * 0.5 * length).tanh()).sqrt();
    let height = |phase: f64| {
        let mut flow = VoxelFlow::new(&grid, &[], water(0.), MEMORY).unwrap();
        flow.fill(|[x, _, z]| z < 0.02 * (number * (x + 0.5 * length)).cos())
            .unwrap();
        let mut most = [0f64; 2];
        let period = std::f64::consts::TAU / rate;
        while flow.time_s() < 4. * period {
            let t = flow.time_s();
            let swing = 1. + 0.6 * (2. * rate * t + phase).sin();
            flow.step(period / 150. * swing).unwrap();
            let all = (0..64).map(|k| -0.0625 + (k as f64 + 0.5) / 512.);
            let wet = all.filter_map(|z| flow.water_at([-0.5 * length + 0.5 * h, 0., z]));
            let level = wet.sum::<f64>() / 512. - 0.0625;
            let turn = usize::from(t > 2. * period);
            most[turn] = most[turn].max(level);
        }
        most[1]
    };
    let (a, b) = (
        height(0.5 * std::f64::consts::PI),
        height(-0.5 * std::f64::consts::PI),
    );
    assert!((a / b - 1.).abs() < 1e-3, "{a} {b}");
}

#[test]
fn water_never_moves_further_than_a_step_may() {
    // The limit falls at once to a tenth. Then the water has to catch up.
    let mut behind = 0.;
    for k in 0..60 {
        let limit = if k < 10 { 1. } else { 0.1 };
        let [dt, moved] = super::mixture::split(f64::MAX, limit, behind);
        assert!(dt > 0. && dt <= limit && moved > 0. && moved <= limit);
        behind += dt - moved;
        if (1..10).contains(&k) || k > 40 {
            assert!((behind - 0.5 * limit).abs() < 1e-12, "{k}: {behind}");
        }
    }
}
