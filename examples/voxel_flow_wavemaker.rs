//! Waves from a piston at the end of a channel, next to linear theory.
//! Run with `cargo run --release --features parallel,cuda --example voxel_flow_wavemaker -- 64 cuda`.
use rheon::{
    CollisionMesh, MeshPolicy,
    voxel_flow::{FlowEnd, FlowGrid, FlowMotion, FlowSettings, FlowSurface, VoxelFlow},
};
use std::{error::Error, f64::consts::TAU, time::Instant};

/// Depth of the water in m. Its density is 1000 kg/m³.
const DEPTH: f64 = 1.;
/// Radians of a wave per m.
const NUMBER: f64 = 1.5;
/// Way of the piston from end to end in m.
const STROKE: f64 = 0.06;
const CHANNEL: [f64; 2] = [-0.75, 30.25];
const TOP: f64 = 0.75;
/// Half of the thickness of the piston.
const HALF: f64 = 0.2;
/// Two places a quarter of a wave apart, where a wave that comes back from
/// the far end cancels.
const GAUGES: [f64; 2] = [5., 5. + 0.25 * TAU / NUMBER];
/// Periods before the measurement, and periods that it takes.
const PERIODS: [f64; 2] = [9., 4.];

fn block(low: [f64; 3], high: [f64; 3]) -> Result<CollisionMesh, Box<dyn Error>> {
    let corner = |k: usize| std::array::from_fn(|d| if k >> d & 1 == 1 { high[d] } else { low[d] });
    let sides = [
        [0, 4, 6, 2],
        [1, 3, 7, 5],
        [0, 1, 5, 4],
        [2, 6, 7, 3],
        [0, 2, 3, 1],
        [4, 5, 7, 6],
    ];
    Ok(CollisionMesh::new(
        (0..8).map(corner).collect(),
        sides
            .iter()
            .flat_map(|[a, b, c, d]| [[*a, *b, *c], [*a, *c, *d]])
            .collect(),
        MeshPolicy::TwoSidedSurface,
    )?)
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let (args, cuda) = match args.as_slice() {
        [args @ .., last] if last == "cuda" => (args, true),
        args => (args, false),
    };
    let [cells] = args else {
        return Err("expected cells per m and [cuda]".into());
    };
    let n = cells.parse::<u32>()?;
    if !n.is_power_of_two() || !(16..=128).contains(&n) {
        return Err("choose 16, 32, 64 or 128 cells".into());
    }
    // Finer boxes around the surface, in a slice four of the finest cells wide.
    let fine = 1. / f64::from(n);
    let first = 0.125;
    let width = first;
    let mut grid = FlowGrid {
        origin_m: [CHANNEL[0], 0., -DEPTH],
        spacing_m: first,
        counts: [CHANNEL[1] - CHANNEL[0], width, DEPTH + TOP].map(|v| (v / first).round() as usize),
        boxes: Vec::new(),
        ends: [[FlowEnd::Slip; 2]; 3],
    };
    let mut parent = 0;
    for k in 0..(n / 8).ilog2() {
        let room = 0.08 + 0.3 / f64::from(1 << k);
        // A box has at most 1000 cubes along an axis.
        let far = [CHANNEL[1], 14., 6.9][(k as usize).saturating_sub(1)];
        let along = [CHANNEL[0], far];
        parent = grid.refine(parent, [along, [0., width], [-room, room]])?;
    }
    let settings = FlowSettings {
        surface: Some(FlowSurface::new(0.)),
        ..FlowSettings::new(1., 1000., 1e-6)
    };
    // The piston reaches through the floor and both sides, but not to the top.
    let piston = block([-HALF, -1., -2. * DEPTH], [HALF, 1., 0.45])?;
    let mut flow = VoxelFlow::with_moving(&grid, &[], &[&piston], settings, 8 << 30)?;
    if cuda {
        flow.use_cuda()?;
    }
    eprintln!("{} cells in {} boxes", flow.cell_count(), grid.boxes.len());

    let gravity = FlowSurface::new(0.).gravity_m_s2;
    let kh = NUMBER * DEPTH;
    let rate = (gravity * NUMBER * kh.tanh()).sqrt();
    let period = TAU / rate;
    let ratio = 2. * ((2. * kh).cosh() - 1.) / ((2. * kh).sinh() + 2. * kh);
    let group = 0.5 * rate / NUMBER * (1. + 2. * kh / (2. * kh).sinh());
    let energy = |height: f64| 0.125 * 1000. * gravity * height * height * group;

    println!("time,dt,iterations,place,force,height,height2,volume");
    let start = Instant::now();
    let begin = PERIODS[0] * period;
    let end = begin + PERIODS[1] * period;
    let volume = flow.water_m3();
    let (mut waves, mut power, mut time, mut steps) = ([[0.; 2]; 2], 0., 0., 0);
    let (mut next, mut last) = (0., 0.);
    while end - flow.time_s() > 1e-9 * end {
        let t = flow.time_s();
        let longest = (period / 64.).min(end - t);
        // The stroke grows over the first period.
        let speed = |t: f64| {
            let grown = (t / period).min(1.);
            0.5 * STROKE * rate * grown * (rate * t).sin()
        };
        let before = flow.pose(0).map_or(0., |p| p.place_m[0]);
        let motion = FlowMotion {
            velocity_m_s: [speed(t + longest), 0., 0.],
            ..FlowMotion::default()
        };
        flow.set_motion(0, motion)?;
        let step = flow.step(longest)?;
        steps += 1;
        let place = flow.pose(0).map_or(0., |p| p.place_m[0]);
        let force = flow.loads()[0].force_n()[0];
        let measured = t >= begin;
        if measured {
            power -= force * (place - before) / width;
            time += step.dt_s;
        }
        if step.time_s < next {
            continue;
        }
        next += period / 32.;
        let since = step.time_s - last;
        last = step.time_s;
        flow.fetch()?;
        let heights = GAUGES.map(|x| {
            let count = (2. * 0.375 / fine) as usize;
            let z = |k: usize| -0.375 + (k as f64 + 0.5) * fine;
            let wet = (0..count).filter_map(|k| flow.water_at([x, 0.5 * width, z(k)]));
            wet.sum::<f64>() * fine - 0.375
        });
        if measured {
            let (sin, cos) = (rate * step.time_s).sin_cos();
            for (wave, height) in waves.iter_mut().zip(heights) {
                wave[0] += since * height * cos;
                wave[1] += since * height * sin;
            }
        }
        println!(
            "{:.5},{:.3e},{},{place:.6},{:.4},{:.6},{:.6},{:.3e}",
            step.time_s,
            step.dt_s,
            step.iterations[0],
            force / width,
            heights[0],
            heights[1],
            flow.water_m3() / volume - 1.
        );
    }
    let elapsed = start.elapsed().as_secs_f64();
    eprintln!(
        "{steps} steps in {elapsed:.1} s, {:.1} million cell steps/s",
        f64::from(steps) * flow.cell_count() as f64 / elapsed / 1e6
    );
    let heights = waves.map(|[a, b]| 4. * a.hypot(b) / time);
    eprintln!(
        "wave height over stroke {:.3} and {:.3}, in linear theory {ratio:.3}",
        heights[0] / STROKE,
        heights[1] / STROKE
    );
    eprintln!(
        "power {:.3} W/m, in linear theory {:.3}",
        power / time,
        energy(ratio * STROKE)
    );
    Ok(())
}
