//! Force on a cylinder that swings to and fro in fluid at rest.
//! Run with `cargo run --release --features parallel,cuda --example voxel_flow_oscillation -- 32 5 cuda`.
use rheon::{
    CollisionMesh, MeshPolicy,
    voxel_flow::{FlowEnd, FlowGrid, FlowMotion, FlowSettings, VoxelFlow},
};
use std::{
    error::Error,
    f64::consts::{PI, TAU},
    time::Instant,
};

/// The diameter, the largest speed and the density are one.
const REYNOLDS: f64 = 100.;
/// Largest speed times the period over the diameter (Keulegan-Carpenter).
const PERIOD: f64 = 5.;
/// The tank in diameters. The cylinder swings along X.
const TANK: [f64; 2] = [70., 50.];

/// A long cylinder along Z.
fn cylinder(half: f64) -> Result<CollisionMesh, Box<dyn Error>> {
    const PARTS: usize = 96;
    let mut points = Vec::new();
    for z in [-half, half] {
        for p in 0..PARTS {
            let (sin, cos) = (TAU * p as f64 / PARTS as f64).sin_cos();
            points.push([0.5 * cos, 0.5 * sin, z]);
        }
        points.push([0., 0., z]);
    }
    let high = PARTS + 1;
    let mut faces = Vec::new();
    for a in 0..PARTS {
        let b = (a + 1) % PARTS;
        faces.extend([[PARTS, b, a], [high + PARTS, high + a, high + b]]);
        faces.extend([[a, b, high + b], [a, high + b, high + a]]);
    }
    Ok(CollisionMesh::new(
        points,
        faces,
        MeshPolicy::TwoSidedSurface,
    )?)
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let (args, cuda) = match args.as_slice() {
        [args @ .., last] if last == "cuda" => (args, true),
        args => (args, false),
    };
    let [cells, periods] = args else {
        return Err("expected cells per diameter, periods and [cuda]".into());
    };
    let (n, periods) = (cells.parse::<u32>()?, periods.parse::<f64>()?);
    if !n.is_power_of_two() || !(8..=128).contains(&n) || !(2. ..=100.).contains(&periods) {
        return Err("choose 8, 16, 32, 64 or 128 cells and 2 to 100 periods".into());
    }
    let mut grid = FlowGrid {
        origin_m: [-0.5 * TANK[0], -0.5 * TANK[1], 0.],
        spacing_m: 1.,
        counts: [TANK[0] as usize, TANK[1] as usize, 1],
        boxes: Vec::new(),
        ends: [[FlowEnd::Slip; 2]; 3],
    };
    let swing = PERIOD / TAU;
    let mut parent = 0;
    for k in 0..n.ilog2() {
        // The room around the way halves from box to box.
        let room = 0.4 + 8. / f64::from(1 << k);
        let [x, y] = [swing + 0.5 + room, 0.5 + room];
        parent = grid.refine(parent, [[-x, x], [-y, y], [0., 1.]])?;
    }
    let settings = FlowSettings::new(1., 1., 1. / REYNOLDS);
    let mesh = cylinder(4.)?;
    let mut flow = VoxelFlow::with_moving(&grid, &[], &[&mesh], settings, 8 << 30)?;
    if cuda {
        flow.use_cuda()?;
    }
    eprintln!("{} cells in {} boxes", flow.cell_count(), grid.boxes.len());
    println!("periods,dt,iterations,place,force,pressure,friction,lift");
    let start = Instant::now();
    let end = periods * PERIOD;
    // Sums for the two coefficients of Morison's equation, in the last period.
    let (mut drag, mut mass, mut largest, mut steps) = ([0.; 2], [0.; 2], 0f64, 0);
    while end - flow.time_s() > 1e-9 * end {
        let t = flow.time_s();
        let longest = (0.5 / f64::from(n)).min(end - t);
        let motion = FlowMotion {
            velocity_m_s: [-(TAU * (t + longest) / PERIOD).cos(), 0., 0.],
            ..FlowMotion::default()
        };
        flow.set_motion(0, motion)?;
        let step = flow.step(longest)?;
        steps += 1;
        let load = flow.loads()[0];
        let force = load.force_n();
        // Forces act at the middle of the step.
        let phase = TAU * (t + 0.5 * step.dt_s) / PERIOD;
        let (speed, gain) = (-phase.cos(), TAU / PERIOD * phase.sin());
        println!(
            "{:.5},{:.3e},{},{:.5},{:.5},{:.5},{:.5},{:.5}",
            step.time_s / PERIOD,
            step.dt_s,
            step.iterations[2],
            flow.pose(0).map_or(0., |p| p.place_m[0]),
            force[0],
            load.pressure_n[0],
            load.friction_n[0],
            force[1]
        );
        if t >= end - PERIOD - 1e-9 {
            // Both terms are orthogonal over a period.
            let terms = [-0.5 * speed * speed.abs(), -0.25 * PI * gain];
            for (sums, term) in [&mut drag, &mut mass].into_iter().zip(terms) {
                sums[0] += step.dt_s * term * force[0];
                sums[1] += step.dt_s * term * term;
            }
            largest = largest.max(force[0].abs());
        }
    }
    let elapsed = start.elapsed().as_secs_f64();
    eprintln!(
        "{steps} steps in {elapsed:.1} s, {:.1} million cell steps/s",
        f64::from(steps) * flow.cell_count() as f64 / elapsed / 1e6
    );
    eprintln!(
        "last period: drag coefficient {:.3}, mass coefficient {:.3}, largest force over the dynamic pressure {:.3}",
        drag[0] / drag[1],
        mass[0] / mass[1],
        2. * largest
    );
    Ok(())
}
