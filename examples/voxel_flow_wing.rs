//! Lift and drag of a wing on boxes of ever smaller cubes.
//! Run with `cargo run --release --features parallel --example voxel_flow_wing -- 48 8 15 3.3`.
use rheon::{
    CollisionMesh, MeshPolicy,
    voxel_flow::{FlowGrid, FlowSettings, VoxelFlow},
};
use std::{error::Error, f64::consts::PI, time::Instant};

/// Chord, speed and density are 1. The stream flows along X, the lift acts
/// along Y and the wing extends along Z from a mirror at 0.
struct Case {
    thickness: f64,
    reynolds: f64,
    eddy_constant: f64,
}

/// A thick section at a high speed, and a thinner one in a slow viscous flow.
const TURBULENT: Case = Case {
    thickness: 0.15,
    reynolds: 1.5e6,
    eddy_constant: 0.5,
};
const LAMINAR: Case = Case {
    thickness: 0.12,
    reynolds: 500.,
    eddy_constant: 0.,
};

/// Half of the thickness of a symmetric NACA section at a distance from its
/// nose, with a sharp tail.
fn half_thickness(x: f64, thickness: f64) -> f64 {
    let series =
        0.2969 * x.sqrt() - 0.126 * x - 0.3516 * x * x + 0.2843 * x.powi(3) - 0.1036 * x.powi(4);
    5. * thickness * series
}

/// Outline from the tail over the top to the nose and back below, nose up.
/// The origin is at a quarter of the chord.
fn outline(panels: usize, thickness: f64, degrees: f64) -> Vec<[f64; 2]> {
    let (sin, cos) = degrees.to_radians().sin_cos();
    let points = (0..2 * panels).map(|s| {
        let x = 0.5 * (1. + (PI * s as f64 / panels as f64).cos());
        let y = match s {
            _ if s == 0 || s == panels => 0.,
            _ if s < panels => half_thickness(x, thickness),
            _ => -half_thickness(x, thickness),
        };
        [(x - 0.25) * cos + y * sin, y * cos - (x - 0.25) * sin]
    });
    points.collect()
}

/// A straight wing from beyond the mirror to a flat tip.
fn wing(outline: &[[f64; 2]], tip: f64) -> Result<CollisionMesh, Box<dyn Error>> {
    let count = outline.len();
    let ends = outline
        .iter()
        .flat_map(|&[x, y]| [[x, y, -1.], [x, y, tip]]);
    let at = |s: usize| 2 * (s % count);
    let mut faces = Vec::new();
    for s in 0..count {
        let [a, b] = [at(s), at(s + 1)];
        faces.extend([[a, b, b + 1], [a, b + 1, a + 1]]);
    }
    // Strips between the upper and lower points at the same distance.
    for s in 0..count / 2 {
        let [a, b, c, d] = [at(s), at(s + 1), at(count - s - 1), at(count - s)];
        for [i, j, k] in [[a, b, c], [a, c, d]] {
            if i != j && j != k && k != i {
                faces.extend([[i, k, j], [i + 1, j + 1, k + 1]]);
            }
        }
    }
    let policy = MeshPolicy::TwoSidedSurface;
    Ok(CollisionMesh::new(ends.collect(), faces, policy)?)
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let (args, cuda) = match args.as_slice() {
        [args @ .., last] if last == "cuda" => (args, true),
        args => (args, false),
    };
    let (args, case) = match args {
        [args @ .., last] if last == "laminar" => (args, LAMINAR),
        args => (args, TURBULENT),
    };
    let (args, span) = match args {
        [args @ .., span] if args.len() == 3 => (args, Some(span.parse::<f64>()?)),
        args => (args, None),
    };
    let [cells, degrees, seconds] = args else {
        return Err(
            "expected cells per chord, degrees, seconds, [half span], [laminar] and [cuda]".into(),
        );
    };
    let cells = cells.parse::<u32>()?;
    let degrees = degrees.parse::<f64>()?;
    let end = seconds.parse::<f64>()?;
    if !(16..=512).contains(&cells)
        || !(-15. ..=15.).contains(&degrees)
        || !(0. ..=200.).contains(&end)
        || span.is_some_and(|s| !(0.5..=10.).contains(&s))
    {
        return Err("choose 16 to 512 cells, up to 15 degrees and a half span of 0.5 to 10".into());
    }
    let outline = outline(96, case.thickness, degrees);
    let h = 1. / f64::from(cells);
    // The largest cubes are between a sixth and a third of the chord.
    let boxes = (cells / 3).ilog2();
    let largest = h * f64::from(1u32 << boxes);
    // A section fills a thin slice of the tank between two mirrors.
    let depth = span.map_or(largest, |s| s + 12.);
    let range = |d: usize| {
        let all = outline.iter().map(|p| p[d]);
        [
            all.clone().fold(f64::MAX, f64::min),
            all.fold(f64::MIN, f64::max),
        ]
    };
    let body = [range(0), range(1), [0., span.unwrap_or(depth)]];
    let tank = [[-15., 15.], [-15., 15.], [0., depth]];
    let mut grid = FlowGrid::around(body, tank, h, boxes, 0.1)?;
    // The lift depends on where the thin tail ends, so halve the cubes
    // there twice.
    let (sin, cos) = degrees.to_radians().sin_cos();
    let mut parent = boxes as usize;
    for share in [1., 0.5] {
        let reach = share * (0.05 + 4. * h);
        let around = |x: f64| [x - reach, x + reach];
        let deep = span.map_or(depth, |s| s + reach);
        let tail = [around(0.75 * cos), around(-0.75 * sin), [0., deep]];
        parent = grid.refine(parent, tail)?;
    }

    let mesh = wing(&outline, span.unwrap_or(depth + 1.))?;
    let settings = FlowSettings {
        eddy_constant: case.eddy_constant,
        ..FlowSettings::new(1., 1., 1. / case.reynolds)
    };
    let mut flow = VoxelFlow::new(&grid, &[&mesh], settings, 16 << 30)?;
    if cuda {
        flow.use_cuda()?;
    }
    eprintln!("{} cells in {} boxes", flow.cell_count(), grid.boxes.len());
    println!("s,lift,pressure_drag,friction_drag,moment");
    let unit = 0.5 * span.unwrap_or(depth);
    let (start, mut steps, mut next) = (Instant::now(), 0., 0.);
    let mut iterations = 0;
    let (mut mean, mut duration) = ([0.; 4], 0.);
    while end - flow.time_s() > 1e-9 * end {
        let step = flow.step(end - flow.time_s())?;
        steps += 1.;
        iterations += step.iterations.iter().sum::<usize>();
        let load = flow.loads()[0];
        // The moment about the quarter chord raises the nose.
        let values = [
            load.force_n()[1],
            load.pressure_n[0],
            load.friction_n[0],
            -load.moment_nm([0.; 3])[2],
        ]
        .map(|v| v / unit);
        if step.time_s > 0.9 * end {
            for (m, v) in mean.iter_mut().zip(values) {
                *m += v * step.dt_s;
            }
            duration += step.dt_s;
        }
        if step.time_s >= next || step.time_s >= end {
            next += end / 30.;
            let [lift, pressure, friction, moment] = values;
            println!(
                "{:.3},{lift:.4},{pressure:.4},{friction:.4},{moment:.4}",
                step.time_s
            );
        }
    }
    let seconds = start.elapsed().as_secs_f64();
    let speed = steps * flow.cell_count() as f64 / seconds / 1e6;
    eprintln!("{steps} steps in {seconds:.1} s, {speed:.2} million cells per second");
    eprintln!(
        "{:.1} pressure iterations per stage",
        iterations as f64 / (3. * steps)
    );
    let [lift, pressure, friction, moment] = mean.map(|m| m / duration);
    eprintln!(
        "last tenth: lift {lift:.4}, pressure drag {pressure:.4}, friction {friction:.4}, moment {moment:.4}"
    );
    Ok(())
}
