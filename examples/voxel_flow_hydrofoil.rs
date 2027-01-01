//! Waves behind a hydrofoil below the surface against measurements of
//! J. H. Duncan, Proc. R. Soc. Lond. A 377 (1981).
//! Run with `cargo run --release --features parallel --example voxel_flow_hydrofoil -- 32 25 2`.
//!
//! A NACA 0012 section at 5 degrees moves at a Froude number of 0.567 with its
//! nose 9/7 chords below still water. Chord and speed are 1.
use rheon::{
    CollisionMesh, MeshPolicy,
    voxel_flow::{FlowEnd, FlowGrid, FlowSettings, FlowSurface, VoxelFlow},
};
use std::{error::Error, f64::consts::PI, time::Instant};

const FROUDE: f64 = 0.567;
const REYNOLDS: f64 = 144_855.;
const DEGREES: f64 = 5.;
const DEPTH: f64 = 9. / 7.;

/// Distance behind the nose and height of the measured crests and troughs,
/// read from figure 9 of <https://arxiv.org/abs/2002.04885>.
const MEASURED: [[f64; 2]; 6] = [
    [1.65, -0.057],
    [2.94, 0.037],
    [3.97, -0.037],
    [4.94, 0.036],
    [5.93, -0.032],
    [6.90, 0.040],
];

/// The section from its tail over the top to the nose and back, nose up.
fn outline(panels: usize) -> Vec<[f64; 2]> {
    let (sin, cos) = DEGREES.to_radians().sin_cos();
    let points = (0..2 * panels).map(|s| {
        let x = 0.5 * (1. + (PI * s as f64 / panels as f64).cos());
        let half = 0.6
            * (0.2969 * x.sqrt() - 0.126 * x - 0.3516 * x * x + 0.2843 * x.powi(3)
                - 0.1036 * x.powi(4));
        let y = match s {
            _ if s == 0 || s == panels => 0.,
            _ if s < panels => half,
            _ => -half,
        };
        [x * cos + y * sin, y * cos - x * sin - DEPTH]
    });
    points.collect()
}

/// The section drawn out along Y beyond both mirrors.
fn foil(depth: f64) -> Result<CollisionMesh, Box<dyn Error>> {
    let outline = outline(96);
    let count = outline.len();
    let ends = outline
        .iter()
        .flat_map(|&[x, z]| [[x, depth + 1., z], [x, -1., z]]);
    let at = |s: usize| 2 * (s % count);
    let mut faces = Vec::new();
    for s in 0..count {
        let [a, b] = [at(s), at(s + 1)];
        faces.extend([[a, b, b + 1], [a, b + 1, a + 1]]);
    }
    for s in 0..count / 2 {
        let [a, b, c, d] = [at(s), at(s + 1), at(count - s - 1), at(count - s)];
        for [i, j, k] in [[a, b, c], [a, c, d]] {
            if i != j && j != k && k != i {
                faces.extend([[i, k, j], [i + 1, j + 1, k + 1]]);
            }
        }
    }
    Ok(CollisionMesh::new(
        ends.collect(),
        faces,
        MeshPolicy::TwoSidedSurface,
    )?)
}

/// Height of the surface at a distance behind the nose.
fn height(flow: &VoxelFlow, x: f64, h: f64) -> f64 {
    let count = (0.4 / h).round() as i32;
    let cells = -count..count;
    let wet = cells.map(|k| flow.water_at([x, 0.5 * h, (f64::from(k) + 0.5) * h]));
    wet.flatten().sum::<f64>() * h - f64::from(count) * h
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let (args, cuda) = match args.as_slice() {
        [args @ .., last] if last == "cuda" => (args, true),
        args => (args, false),
    };
    let [cells, seconds, tails] = args else {
        return Err("expected cells per chord, seconds, boxes at the tail and [cuda]".into());
    };
    let tails = tails.parse::<usize>()?;
    let (cells, end) = (cells.parse::<u32>()?, seconds.parse::<f64>()?);
    if !cells.is_power_of_two() || !(16..=128).contains(&cells) || !(0. ..=200.).contains(&end) {
        return Err("choose 16, 32, 64 or 128 cells and up to 200 seconds".into());
    }
    let h = 1. / f64::from(cells);
    let (base, boxes) = (0.25, (cells / 4).ilog2());
    let mut grid = FlowGrid {
        origin_m: [-10., 0., -10.],
        spacing_m: base,
        counts: [104, 1, 56],
        boxes: Vec::new(),
        ends: [
            [FlowEnd::Inlet, FlowEnd::Outlet],
            [FlowEnd::Slip; 2],
            [FlowEnd::Slip; 2],
        ],
    };
    let (sin, cos) = DEGREES.to_radians().sin_cos();
    // Boxes around the surface and around the foil, the smallest ones last.
    let wide = [0., base];
    let mut parent = grid.refine(0, [[-5., 14.], wide, [-3.5, 1.5]])?;
    if boxes > 3 {
        parent = grid.refine(parent, [[-3.5, 12.], wide, [-2.3, 0.8]])?;
    }
    let (mut top, mut low) = (parent, parent);
    // Each box needs some cells between its ends and those of the next.
    let more = (6. * h).max(0.08);
    for k in (0..2).rev() {
        let size = f64::from(1u32 << k);
        let (x, z) = (0.5 * size, 0.07 + more * size);
        top = grid.refine(top, [[-1.5 - x, 8. + x], wide, [-z, z]])?;
        let reach = 0.02 + more * size;
        low = grid.refine(
            low,
            [
                [-reach, cos + reach],
                wide,
                [-DEPTH - sin - reach, -DEPTH + 0.06 + reach],
            ],
        )?;
    }
    // The lift and so the waves depend on where the thin tail ends.
    for share in [1., 0.5].into_iter().take(tails) {
        let reach = share * (0.05 + 4. * h);
        let around = |v: f64| [v - reach, v + reach];
        low = grid.refine(low, [around(cos), wide, around(-DEPTH - sin)])?;
    }
    let settings = FlowSettings {
        surface: Some(FlowSurface {
            gravity_m_s2: FROUDE.powi(-2),
            level_m: 0.,
            air_density_kg_m3: 1.2,
            air_viscosity_m2_s: 15. / REYNOLDS,
        }),
        ..FlowSettings::new(1., 1000., 1. / REYNOLDS)
    };
    let mut flow = VoxelFlow::new(&grid, &[&foil(base)?], settings, 16 << 30)?;
    if cuda {
        flow.use_cuda()?;
    }
    eprintln!("{} cells in {} boxes", flow.cell_count(), grid.boxes.len());
    let places: Vec<f64> = (0..)
        .map(|k| -1. + 0.05 * f64::from(k))
        .take_while(|x| *x < 8.)
        .collect();
    let (mut mean, mut count) = (vec![0.; places.len()], 0.);
    let (start, mut next, mut steps, mut iterations) = (Instant::now(), 0., 0usize, 0);
    let unit = 500. * base;
    eprintln!("s,lift,drag,first trough,first crest,second trough");
    while flow.time_s() < end {
        let step = flow.step(1.)?;
        steps += 1;
        iterations += step.iterations.iter().sum::<usize>();
        if flow.time_s() < next {
            continue;
        }
        next += 0.25;
        flow.fetch()?;
        let now: Vec<f64> = places.iter().map(|&x| height(&flow, x, h)).collect();
        let [x, _, z] = flow.loads()[0].force_n();
        // The weight of the displaced water is not part of the lift.
        let area = 0.0822 * 1000. * base * FROUDE.powi(-2);
        let near = |k: usize| {
            let close = places
                .iter()
                .zip(&now)
                .filter(|(x, _)| (**x - MEASURED[k][0]).abs() < 0.3);
            let sign = MEASURED[k][1].signum();
            close.map(|(_, y)| y * sign).fold(f64::MIN, f64::max) * sign
        };
        eprintln!(
            "{:.2},{:.4},{:.4},{:.4},{:.4},{:.4}",
            flow.time_s(),
            (z - area) / unit,
            x / unit,
            near(0),
            near(1),
            near(2)
        );
        if flow.time_s() > 0.8 * end {
            count += 1.;
            mean.iter_mut().zip(&now).for_each(|(m, v)| *m += v);
        }
    }
    println!("x,height");
    for (x, v) in places.iter().zip(&mean) {
        println!("{x:.2},{:.5}", v / count);
    }
    let seconds = start.elapsed().as_secs_f64();
    eprintln!(
        "{steps} steps in {seconds:.0} s, {:.1} M cells/s, {:.1} iterations",
        (steps * flow.cell_count()) as f64 / seconds / 1e6,
        iterations as f64 / steps as f64
    );
    Ok(())
}
