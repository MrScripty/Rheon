//! The drum of a washing machine with three lifters turns in a shallow bath.
//! It works on the host or with `cuda`. The scene is cut in half in the
//! middle of the drum. Given a folder, it writes volumes of the water there.
//!
//! `cargo run --release --features parallel,cuda --example voxel_flow_washer -- 4 45 cuda`
//! uses cubes of 4 mm at 45 turns per minute.
use rheon::{
    CollisionMesh, MeshPolicy,
    voxel_flow::{FlowEnd, FlowGrid, FlowMotion, FlowSettings, FlowSurface, VoxelFlow},
};
use std::{error::Error, f64::consts::TAU, path::Path, time::Instant};

#[path = "common/vessel.rs"]
#[allow(dead_code, reason = "the drum is no surface of revolution")]
mod vessel;
use vessel::write_volume;

// Sizes in m. The drum turns about Y.
const RADIUS: f64 = 0.24;
const WALL: f64 = 0.012;
/// Height of a lifter and half of its width at the wall.
const LIFTER: [f64; 2] = [0.05, 0.035];
/// Depth of the bath at rest.
const BATH: f64 = 0.07;
const TANK: [[f64; 3]; 2] = [[-0.264, 0., -0.264], [0.264, 0.144, 0.264]];
/// Turns to reach the full speed, and turns in all.
const START: f64 = 0.5;
const TURNS: f64 = 4.;

/// Distance of the inside of the drum from its axis.
fn inside(angle: f64) -> f64 {
    let third = TAU / 3.;
    let from = (angle - third * (angle / third).round()).abs() * RADIUS / LIFTER[1];
    let bump = if from < 1. {
        0.5 + 0.5 * (0.5 * TAU * from).cos()
    } else {
        0.
    };
    RADIUS - LIFTER[0] * bump
}

fn drum() -> Result<CollisionMesh, Box<dyn Error>> {
    const PARTS: usize = 360;
    let ends = [TANK[0][1] - 0.05, TANK[1][1] + 0.05];
    let mut points = Vec::new();
    for p in 0..PARTS {
        let angle = TAU * p as f64 / PARTS as f64;
        // From outside at the low end around the wall.
        for (r, y) in [
            (RADIUS + WALL, ends[0]),
            (RADIUS + WALL, ends[1]),
            (inside(angle), ends[1]),
            (inside(angle), ends[0]),
        ] {
            points.push([r * angle.cos(), y, r * angle.sin()]);
        }
    }
    let mut faces = Vec::new();
    for p in 0..PARTS {
        let (a, b) = (4 * p, 4 * ((p + 1) % PARTS));
        for k in 0..4 {
            let n = (k + 1) % 4;
            faces.extend([[a + k, b + k, b + n], [a + k, b + n, a + n]]);
        }
    }
    let policy = MeshPolicy::TwoSidedSurface;
    Ok(CollisionMesh::new(points, faces, policy)?)
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).filter(|a| a != "cuda").collect();
    let cuda = std::env::args().any(|a| a == "cuda");
    let (size, rpm, folder) = match args.as_slice() {
        [size, rpm] => (size.parse::<f64>()?, rpm.parse::<f64>()?, None),
        [size, rpm, folder] => (size.parse()?, rpm.parse()?, Some(Path::new(folder))),
        _ => return Err("expected the cubes in mm, turns per minute, [cuda] and [folder]".into()),
    };
    if ![2., 3., 4., 6.].contains(&size) || !(1. ..=200.).contains(&rpm) {
        return Err("choose cubes of 2, 3, 4 or 6 mm and 1 to 200 turns per minute".into());
    }
    let h = 1e-3 * size;
    let grid = FlowGrid {
        origin_m: TANK[0],
        spacing_m: h,
        counts: std::array::from_fn(|d| ((TANK[1][d] - TANK[0][d]) / h).round() as usize),
        boxes: Vec::new(),
        ends: [[FlowEnd::Slip; 2]; 3],
    };
    let settings = FlowSettings {
        surface: Some(FlowSurface::new(0.)),
        ..FlowSettings::new(1., 1000., 1e-6)
    };
    let mut flow = VoxelFlow::with_moving(&grid, &[], &[&drum()?], settings, 4 << 30)?;
    flow.fill(|[x, _, z]| x.hypot(z) < RADIUS + 0.5 * WALL && z < BATH - RADIUS)?;
    let all = flow.water_m3();
    eprintln!("{} cells, {:.2} l of water", flow.cell_count(), 2e3 * all);
    if cuda {
        flow.use_cuda()?;
    }
    let full = rpm * TAU / 60.;
    let begin = START * TAU / full * 2.;
    let end = begin + (TURNS - START) * TAU / full;
    println!("s,turns,torque in Nm,power in W,lost in parts");
    let (clock, mut steps, mut frame) = (Instant::now(), 0, 0);
    let (mut turns, mut next) = (0., 0.);
    // Time and angular momentum since the last line, and in the last turns.
    let (mut part, mut late) = ([0.; 2], [0.; 2]);
    while flow.time_s() < end {
        let spin = full * ((flow.time_s() + 2e-3) / begin).min(1.);
        let motion = FlowMotion {
            spin_rad_s: [0., spin, 0.],
            ..FlowMotion::default()
        };
        flow.set_motion(0, motion)?;
        let dt = flow.step(2e-3)?.dt_s;
        steps += 1;
        turns += spin * dt / TAU;
        // The drum gives this to both halves of the water.
        let torque = -2. * flow.loads()[0].moment_nm([0.; 3])[1];
        part = [part[0] + dt, part[1] + torque * dt];
        if turns > 0.5 * TURNS {
            late = [late[0] + dt, late[1] + torque * dt];
        }
        if flow.time_s() < next {
            continue;
        }
        next += 0.05;
        let mean = part[1] / part[0];
        part = [0.; 2];
        flow.fetch()?;
        println!(
            "{:.3},{turns:.3},{mean:.3},{:.3},{:.1e}",
            flow.time_s(),
            mean * spin,
            flow.water_m3() / all - 1.
        );
        if let Some(folder) = folder {
            write_volume(&flow, folder, frame, TANK, h)?;
            frame += 1;
        }
    }
    let mean = late[1] / late[0];
    eprintln!(
        "{steps} steps in {:.1} s, mean torque {mean:.3} Nm, power {:.3} W",
        clock.elapsed().as_secs_f64(),
        mean * full
    );
    Ok(())
}
