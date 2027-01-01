//! A channel full of waves that zones at its ends keep up.
//! Run with `cargo run --release --features parallel,cuda --example voxel_flow_sea -- 32 1.5 0.02 0 cuda`.
use rheon::voxel_flow::{
    FlowEnd, FlowGrid, FlowSea, FlowSettings, FlowSurface, FlowWave, VoxelFlow,
};
use std::{error::Error, f64::consts::TAU, time::Instant};

/// Length of the waves and depth of the water in m.
const LENGTH: f64 = 2.;
const DEPTH: f64 = 1.;
const GRAVITY: f64 = 9.81;
/// Waves between the zones.
const MIDDLE: f64 = 3.;
/// Periods until the measurement, and of it.
const START: f64 = 12.;
const MEASURE: f64 = 2.;
const PROBES: usize = 25;

/// Parts of a wave that runs to one side and of one that runs back, from the
/// height at some places over time. Returns their size and their angle.
fn split(samples: &[(f64, f64, Vec<f64>)], number: f64, rate: f64, back: f64) -> [[f64; 2]; 2] {
    let middle = |p: usize| (p as f64 / (PROBES - 1) as f64 - 0.5) * (MIDDLE - 1.) * LENGTH;
    // Least squares for a cos(kx - wt) + b sin(kx - wt) + c cos(kx + vt) + d sin(kx + vt).
    let mut m = [[0f64; 5]; 4];
    for (t, dt, heights) in samples {
        for (p, height) in heights.iter().enumerate() {
            let (on, off) = (number * middle(p) - rate * t, number * middle(p) + back * t);
            let row = [on.cos(), on.sin(), off.cos(), off.sin(), *height];
            for i in 0..4 {
                for j in 0..5 {
                    m[i][j] += dt * row[i] * row[j];
                }
            }
        }
    }
    for i in 0..4 {
        for j in i + 1..4 {
            let part = m[j][i] / m[i][i];
            let row = m[i];
            m[j].iter_mut().zip(row).for_each(|(a, b)| *a -= part * b);
        }
    }
    let mut x = [0.; 4];
    for i in (0..4).rev() {
        let sum: f64 = (i + 1..4).map(|j| m[i][j] * x[j]).sum();
        x[i] = (m[i][4] - sum) / m[i][i];
    }
    [[x[0], x[1]], [x[2], x[3]]].map(|[a, b]: [f64; 2]| [a.hypot(b), b.atan2(a)])
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let (args, cuda) = match args.as_slice() {
        [args @ .., last] if last == "cuda" => (args, true),
        args => (args, false),
    };
    let [cells, zone, height, stream] = args else {
        return Err(
            "expected cells and zone per wave length, height over length, stream in m/s and [cuda]"
                .into(),
        );
    };
    let n = cells.parse::<u32>()?;
    let [zone, height, stream] = [
        zone.parse::<f64>()?,
        height.parse::<f64>()?,
        stream.parse()?,
    ];
    if !(8..=128).contains(&n) || !(0.5..=4.).contains(&zone) || !(0. ..=5.).contains(&stream) {
        return Err("choose 8 to 128 cells, a zone of 0.5 to 4 and a stream of 0 to 5 m/s".into());
    }
    let h = LENGTH / f64::from(n);
    let half = 0.5 * LENGTH * MIDDLE + (zone * LENGTH / h).ceil() * h;
    let size = [2. * half, 4. * h, 1.5 * DEPTH];
    let mut grid = FlowGrid {
        origin_m: [-half, -2. * h, -DEPTH],
        spacing_m: h,
        counts: size.map(|v| (v / h).round() as usize),
        boxes: Vec::new(),
        ends: [[FlowEnd::Slip; 2]; 3],
    };
    if stream > 0. {
        grid.ends[0] = [FlowEnd::Inlet, FlowEnd::Outlet];
    }
    let settings = FlowSettings {
        surface: Some(FlowSurface {
            gravity_m_s2: GRAVITY,
            ..FlowSurface::new(0.)
        }),
        ..FlowSettings::new(if stream > 0. { stream } else { 1. }, 1000., 1e-6)
    };
    let wave = FlowWave {
        amplitude_m: 0.5 * height * LENGTH,
        length_m: LENGTH,
        heading_rad: 0.,
        phase_rad: 0.,
    };
    let sea = FlowSea {
        waves: vec![wave],
        zones_m: [[zone * LENGTH; 2], [0.; 2]],
    };
    let mut flow = VoxelFlow::new(&grid, &[], settings, 8 << 30)?;
    flow.set_sea(&sea)?;
    if cuda {
        flow.use_cuda()?;
    }
    let number = TAU / LENGTH;
    let own = TAU / wave.period_s(GRAVITY, DEPTH);
    let (rate, back) = (own + number * stream, own - number * stream);
    let period = TAU / rate;
    let (start, mut steps, mut samples) = (Instant::now(), 0, Vec::new());
    let (mut next, each) = (START * period, period / 32.);
    while flow.time_s() < (START + MEASURE) * period {
        let step = flow.step(period / 64.)?;
        steps += 1;
        if step.time_s < next {
            continue;
        }
        next += each;
        flow.fetch()?;
        let column = |p: usize| {
            let x = (p as f64 / (PROBES - 1) as f64 - 0.5) * (MIDDLE - 1.) * LENGTH;
            let wet = (0..grid.counts[2])
                .filter_map(|k| flow.water_at([x, 0.5 * h, -DEPTH + (k as f64 + 0.5) * h]));
            wet.sum::<f64>() * h - DEPTH
        };
        samples.push((step.time_s, each, (0..PROBES).map(column).collect()));
    }
    let elapsed = start.elapsed().as_secs_f64();
    eprintln!(
        "{} cells, {steps} steps in {elapsed:.1} s",
        flow.cell_count()
    );
    let [on, off] = split(&samples, number, rate, back);
    println!(
        "forward {:.4} of the height, {:.2} degrees ahead, backward {:.4}",
        on[0] / wave.amplitude_m,
        on[1].to_degrees(),
        off[0] / wave.amplitude_m
    );
    Ok(())
}
