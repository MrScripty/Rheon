//! Drag of a Wigley hull held fixed in a stream with waves, on boxes of ever
//! smaller cubes.
//! Run with `cargo run --release --features parallel,cuda --example voxel_flow_ship -- 128 0.316 10 cuda`.
use rheon::voxel_flow::{FlowEnd, FlowGrid, FlowSettings, FlowSurface, VoxelFlow};
use std::{error::Error, f64::consts::PI, time::Instant};

#[path = "common/wigley.rs"]
mod wigley;
use wigley::{DENSITY, GRAVITY, INSET, LENGTH, VISCOSITY, hull};

/// The tank ends at the middle of the hull. The still surface is at zero.
/// Lengths are in units of that of the hull.
const TANK: [[f64; 2]; 3] = [[-1.5, 3.], [0., 2.], [-1.5, 0.5]];
/// Around the hull and the waves next to it.
const HULL: [[f64; 2]; 3] = [[-0.5, 0.5], [0., 0.05], [-0.0625, 0.025]];
/// Cubes per length of the largest ones.
const LARGEST: u32 = 8;

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let (args, cuda) = match args.as_slice() {
        [args @ .., last] if last == "cuda" => (args, true),
        args => (args, false),
    };
    let [cells, froude, lengths] = args else {
        return Err("expected cells per length, Froude number, way in lengths and [cuda]".into());
    };
    let n = cells.parse::<u32>()?;
    let [froude, way] = [froude.parse::<f64>()?, lengths.parse::<f64>()?];
    if !n.is_power_of_two()
        || !(64..=512).contains(&n)
        || !(0.1..=0.6).contains(&froude)
        || !(1. ..=100.).contains(&way)
    {
        return Err(
            "choose 64, 128, 256 or 512 cells, a Froude number of 0.1 to 0.6 and 1 to 100 lengths"
                .into(),
        );
    }
    let speed = froude * (GRAVITY * LENGTH).sqrt();
    let h = 1. / f64::from(n);
    let largest = f64::from(LARGEST);
    let mut grid = FlowGrid {
        origin_m: TANK.map(|[low, _]| low * LENGTH),
        spacing_m: LENGTH / largest,
        counts: TANK.map(|[low, high]| ((high - low) * largest).round() as usize),
        boxes: Vec::new(),
        ends: [
            [FlowEnd::Inlet, FlowEnd::Outlet],
            [FlowEnd::Slip; 2],
            [FlowEnd::Slip; 2],
        ],
    };
    // Each box leaves twice as much room around the hull as the next one.
    let boxes = (n / LARGEST).ilog2();
    let mut parent = 0;
    for k in (0..boxes).rev() {
        let size = f64::from(1u32 << k);
        let room = size * (6. * h).max(0.02);
        // Waves spread behind the hull.
        let behind = (2. * room).min(1.5);
        let [x, y, z] = HULL;
        let region = [
            [x[0] - room, x[1] + behind],
            [0., y[1] + room],
            [z[0] - room, z[1] + room],
        ];
        parent = grid.refine(parent, region.map(|r| r.map(|v| v * LENGTH)))?;
    }
    let (mesh, wetted) = hull(INSET * h)?;
    let settings = FlowSettings {
        surface: Some(FlowSurface {
            gravity_m_s2: GRAVITY,
            ..FlowSurface::new(0.)
        }),
        eddy_constant: 0.5,
        ..FlowSettings::new(speed, DENSITY, VISCOSITY)
    };
    let mut flow = VoxelFlow::new(&grid, &[&mesh], settings, 24 << 30)?;
    if cuda {
        flow.use_cuda()?;
    }
    eprintln!(
        "{} cells in {} boxes, {speed:.3} m/s, Reynolds number {:.3e}, wetted surface {wetted:.4}",
        flow.cell_count(),
        grid.boxes.len(),
        speed * LENGTH / VISCOSITY
    );
    println!("lengths,dt,iterations,drag,friction,lift");
    let start = Instant::now();
    let unit = 0.5 * DENSITY * speed * speed * LENGTH * LENGTH * wetted;
    let end = way * LENGTH / speed;
    let mut samples = Vec::new();
    while end - flow.time_s() > 1e-9 * end {
        let step = flow.step(end - flow.time_s())?;
        // Half of the hull lies in the tank.
        let load = flow.loads()[0];
        let drag = 2. * load.force_n()[0] / unit;
        let friction = 2. * load.friction_n[0] / unit;
        let gone = step.time_s * speed / LENGTH;
        samples.push([gone, step.dt_s, drag, friction]);
        println!(
            "{gone:.4},{:.3e},{},{drag:.6},{friction:.6},{:.4}",
            step.dt_s,
            step.iterations[0],
            2. * load.force_n()[2] / unit
        );
    }
    let elapsed = start.elapsed().as_secs_f64();
    eprintln!(
        "{} steps in {elapsed:.1} s, {:.2} million cell steps/s",
        samples.len(),
        samples.len() as f64 * flow.cell_count() as f64 / elapsed / 1e6
    );
    // The start leaves waves that beat with this period and fade slowly.
    let period = 8. * PI * froude * froude;
    for periods in [3., 2., 1.] {
        let [from, to] = [way - periods * period, way - (periods - 1.) * period];
        if from < 0. {
            continue;
        }
        let part = samples.iter().filter(|s| s[0] > from && s[0] <= to + 1e-9);
        let sum = part.fold([0.; 3], |a, s| {
            [a[0] + s[1], a[1] + s[1] * s[2], a[2] + s[1] * s[3]]
        });
        let [drag, friction] = [1, 2].map(|k| sum[k] / sum[0]);
        eprintln!(
            "{from:.1} to {to:.1} lengths: drag {drag:.5} (friction {friction:.5}, pressure {:.5})",
            drag - friction
        );
    }
    Ok(())
}
