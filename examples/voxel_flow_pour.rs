//! A jug that pours water into a glass.
//! Run with `cargo run --release --features parallel,cuda --example voxel_flow_pour -- 2 cuda`.
//! A folder as last argument gets volumes for pictures.
use rheon::voxel_flow::{
    FlowEnd, FlowGrid, FlowMotion, FlowPose, FlowSettings, FlowSurface, VoxelFlow,
};
use std::{error::Error, f64::consts::PI, path::Path, time::Instant};

#[path = "common/vessel.rs"]
mod vessel;
use vessel::revolve;
#[path = "common/volume.rs"]
mod volume;
use volume::write_volume;

/// Outer radius, height and wall in m.
const GLASS: [f64; 3] = [0.04, 0.1, 0.004];
const JUG: [f64; 3] = [0.044, 0.12, 0.004];
/// Depth of the water in the jug at the start.
const FULL: f64 = 0.065;
/// Place of the lip of the jug at the start and at the end.
const LIP: [[f64; 2]; 2] = [[-0.036, 0.235], [-0.036, 0.13]];
/// Angle in degrees to which the jug turns, the time for it, and the end in s.
const TILT: f64 = 105.;
const TURNING: f64 = 5.;
const END: f64 = 6.;
/// Half of the scene. The other half mirrors it.
const TANK: [[f64; 3]; 2] = [[-0.204, 0., 0.], [0.084, 0.056, 0.288]];

/// Line of a vessel that is open at the top.
fn line([radius, height, wall]: [f64; 3]) -> [[f64; 2]; 6] {
    let inner = radius - wall;
    [
        [0., 0.],
        [radius, 0.],
        [radius, height],
        [inner, height],
        [inner, wall],
        [0., wall],
    ]
}

/// Part of the way at a time, and its change per s. It starts and ends at rest.
fn way(time: f64) -> [f64; 2] {
    let t = (time / TURNING).clamp(0., 1.);
    [t * t * (3. - 2. * t), 6. * t * (1. - t) / TURNING]
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let (args, cuda) = match args.iter().position(|a| a == "cuda") {
        Some(k) => ([&args[..k], &args[k + 1..]].concat(), true),
        None => (args, false),
    };
    let (size, folder) = match args.as_slice() {
        [size] => (size.parse::<f64>()?, None),
        [size, folder] => (size.parse::<f64>()?, Some(Path::new(folder))),
        _ => return Err("expected the size of the cubes in mm, [cuda] and [folder]".into()),
    };
    if ![1., 2., 4.].contains(&size) {
        return Err("choose cubes of 1, 2 or 4 mm".into());
    }
    let h = 1e-3 * size;
    let counts = std::array::from_fn(|d| ((TANK[1][d] - TANK[0][d]) / h).round() as usize);
    let grid = FlowGrid {
        origin_m: TANK[0],
        spacing_m: h,
        counts,
        boxes: Vec::new(),
        ends: [[FlowEnd::Slip; 2]; 3],
    };
    let settings = FlowSettings {
        surface: Some(FlowSurface::new(0.)),
        ..FlowSettings::new(1., 1000., 1e-6)
    };
    let glass = revolve(&line(GLASS), [0.; 3])?;
    // The jug turns about its lip.
    let jug = revolve(&line(JUG), [JUG[0], 0., JUG[1]])?;
    let mut flow = VoxelFlow::with_moving(&grid, &[&glass], &[&jug], settings, 4 << 30)?;
    let [x, z] = LIP[0];
    let start = FlowPose {
        place_m: [x, 0., z],
        ..FlowPose::default()
    };
    flow.set_pose(1, start)?;
    let floor = z - JUG[1] + JUG[2];
    flow.fill(|[px, py, pz]| {
        let inside = (px - x + JUG[0]).hypot(py) < JUG[0] - 0.5 * JUG[2];
        inside && pz > floor - 0.5 * JUG[2] && pz < floor + FULL
    })?;
    let all = flow.water_m3();
    let given = 0.5 * PI * (JUG[0] - JUG[2]).powi(2) * FULL;
    eprintln!(
        "{} cells, {:.1} ml of water, {:.1} ml in an exact jug",
        flow.cell_count(),
        2e6 * all,
        2e6 * given
    );
    if cuda {
        flow.use_cuda()?;
    }
    // Water inside of the glass, in ml.
    let caught = |flow: &VoxelFlow| {
        let mut sum = 0.;
        for k in 0..(GLASS[1] / h).round() as usize {
            for j in 0..counts[1] {
                for i in 0..counts[0] {
                    let c = [i, j, k];
                    let at: [f64; 3] =
                        std::array::from_fn(|d| TANK[0][d] + (c[d] as f64 + 0.5) * h);
                    if at[0].hypot(at[1]) < GLASS[0] - 0.5 * GLASS[2] {
                        let part = flow.water_at(at).zip(flow.open_at(at));
                        sum += part.map_or(0., |(water, open)| water * open);
                    }
                }
            }
        }
        2e6 * sum * h.powi(3)
    };
    println!("s,degrees,glass in ml,lost in parts");
    let (clock, mut steps, mut next, mut frame) = (Instant::now(), 0, 0., 0);
    while flow.time_s() < END {
        let longest = 2e-3;
        let [_, rate] = way(flow.time_s() + longest);
        let spin = rate * TILT.to_radians();
        flow.set_motion(
            1,
            FlowMotion {
                velocity_m_s: [
                    rate * (LIP[1][0] - LIP[0][0]),
                    0.,
                    rate * (LIP[1][1] - LIP[0][1]),
                ],
                spin_rad_s: [0., spin, 0.],
            },
        )?;
        flow.step(longest)?;
        steps += 1;
        if flow.time_s() < next {
            continue;
        }
        next += 0.1;
        flow.fetch()?;
        println!(
            "{:.3},{:.1},{:.1},{:.1e}",
            flow.time_s(),
            way(flow.time_s())[0] * TILT,
            caught(&flow),
            flow.water_m3() / all - 1.
        );
        if let Some(folder) = folder {
            write_volume(&flow, folder, frame, TANK, h)?;
            frame += 1;
        }
    }
    flow.fetch()?;
    let elapsed = clock.elapsed().as_secs_f64();
    eprintln!(
        "{steps} steps in {elapsed:.1} s, {:.1} ml of {:.1} ml in the glass",
        caught(&flow),
        2e6 * flow.water_m3()
    );
    Ok(())
}
