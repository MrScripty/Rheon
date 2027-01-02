use super::surface_tests::{tank, water};
use super::tests::MEMORY;
use super::*;
use std::f64::consts::TAU;

/// Height of the water in a column above the still level.
fn height(flow: &VoxelFlow, x: f64) -> f64 {
    let (mut sum, h) = (0., flow.levels[0].patch.h);
    let low = flow.levels[0].patch.origin[2];
    for k in 0..flow.levels[0].patch.shape.n[2] {
        let at = [x, 0.01 * h, low + (k as f64 + 0.5) * h];
        sum += flow.water_at(at).unwrap() * h;
    }
    sum + low
}

#[test]
fn zones_swallow_waves() {
    // Waves of about 2 m leave the hump in both directions.
    let h = 1. / 16.;
    let mut flow = VoxelFlow::new(&tank([12., 4. * h, 2.], h), &[], water(0.), MEMORY).unwrap();
    let sea = FlowSea {
        zones_m: [[3.; 2], [0.; 2]],
        ..FlowSea::default()
    };
    flow.set_sea(&sea).unwrap();
    flow.fill(|[x, _, z]| z <= 0.05 * (TAU / 2. * x).cos() * (-0.5 * x * x).exp())
        .unwrap();
    let before = flow.water_m3();
    let mut most = 0f64;
    while flow.time_s() < 11. {
        flow.step(0.05).unwrap();
        if flow.time_s() > 9. {
            let all = (-10..=10).map(|k| height(&flow, 0.25 * f64::from(k)).abs());
            most = all.fold(most, f64::max);
        }
    }
    assert!(most < 0.0015, "{most}");
    assert!((flow.water_m3() / before - 1.).abs() < 1e-6);
}

/// Height of the waves over the given one in the middle of a tank, from the
/// first and the last quarter of its length between the zones.
fn heights(stream: bool) -> [f64; 2] {
    let h = 1. / 16.;
    let mut grid = tank([14., 4. * h, 2.], h);
    if stream {
        grid.ends[0] = [FlowEnd::Inlet, FlowEnd::Outlet];
    }
    let mut flow = VoxelFlow::new(&grid, &[], water(0.), MEMORY).unwrap();
    let wave = FlowWave {
        amplitude_m: 0.04,
        length_m: 2.,
        heading_rad: 0.,
        phase_rad: 0.,
    };
    let sea = FlowSea {
        waves: vec![wave],
        zones_m: [[3.; 2], [0.; 2]],
    };
    flow.set_sea(&sea).unwrap();
    let speed = f64::from(u8::from(stream));
    let rate = TAU / wave.period_s(9.81, 1.) + speed * TAU / wave.length_m;
    let period = TAU / rate;
    // The cosine and the sine of the heights at each place over two periods.
    let mut sums = [[0f64; 2]; 16];
    for step in 0..480 {
        flow.step(period / 48.).unwrap();
        if step < 384 {
            continue;
        }
        let (sin, cos) = (rate * flow.time_s()).sin_cos();
        for (k, sum) in sums.iter_mut().enumerate() {
            let high = height(&flow, 0.5 * k as f64 - 3.75);
            sum[0] += high * cos / 48.;
            sum[1] += high * sin / 48.;
        }
    }
    let mean = |part: &[[f64; 2]]| {
        let all: f64 = part.iter().map(|[a, b]| a.hypot(*b)).sum();
        all / part.len() as f64 / wave.amplitude_m
    };
    [mean(&sums[..4]), mean(&sums[12..])]
}

#[test]
fn a_sea_keeps_up_its_waves() {
    for stream in [false, true] {
        let [first, last] = heights(stream);
        assert!((first - 1.).abs() < 0.05, "{first}");
        assert!((last - 1.).abs() < 0.1, "{last}");
    }
}
