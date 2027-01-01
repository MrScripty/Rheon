//! Drag of a sphere in a stream, on boxes of ever smaller cubes.
//! Run with `cargo run --release --features parallel --example voxel_flow_sphere -- 32 100 20`.
use rheon::{
    CollisionMesh, MeshPolicy,
    voxel_flow::{FlowGrid, FlowSettings, VoxelFlow},
};
use std::{
    error::Error,
    f64::consts::{PI, TAU},
    time::Instant,
};

/// A sphere of diameter 1 from flat triangles.
fn sphere() -> Result<CollisionMesh, Box<dyn Error>> {
    let (rings, parts) = (48, 96);
    let mut vertices = vec![[0., 0., 0.5]];
    for r in 1..rings {
        let (ring, z) = (PI * r as f64 / rings as f64).sin_cos();
        for p in 0..parts {
            let (y, x) = (TAU * p as f64 / parts as f64).sin_cos();
            vertices.push([0.5 * ring * x, 0.5 * ring * y, 0.5 * z]);
        }
    }
    let bottom = vertices.len();
    vertices.push([0., 0., -0.5]);
    let at = |r: usize, p: usize| 1 + (r - 1) * parts + p % parts;
    let mut faces = Vec::new();
    for p in 0..parts {
        faces.push([0, at(1, p), at(1, p + 1)]);
        faces.push([bottom, at(rings - 1, p + 1), at(rings - 1, p)]);
        for r in 1..rings - 1 {
            let [a, b, c, d] = [at(r, p), at(r, p + 1), at(r + 1, p), at(r + 1, p + 1)];
            faces.extend([[a, c, d], [a, d, b]]);
        }
    }
    Ok(CollisionMesh::new(
        vertices,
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
    let [cells, reynolds, seconds] = args else {
        return Err("expected cells per diameter, Reynolds number, seconds and [cuda]".into());
    };
    let cells = cells.parse::<u32>()?;
    let reynolds = reynolds.parse::<f64>()?;
    let end = seconds.parse::<f64>()?;
    if !cells.is_power_of_two() || !(8..=256).contains(&cells) || !(1. ..=300.).contains(&reynolds)
    {
        return Err("choose 8, 16, 32 to 256 cells and a Reynolds number from 1 to 300".into());
    }
    // Two cubes per diameter far away, and smaller ones towards the sphere.
    let grid = FlowGrid::around(
        [[-0.5, 0.5]; 3],
        [[-10., 15.], [-10., 10.], [-10., 10.]],
        1. / f64::from(cells),
        cells.ilog2() - 1,
        1.,
    )?;
    let settings = FlowSettings::new(1., 1., 1. / reynolds);
    let mut flow = VoxelFlow::new(&grid, &[&sphere()?], settings, 4 << 30)?;
    if cuda {
        flow.use_cuda()?;
    }
    eprintln!("{} cells in {} boxes", flow.cell_count(), grid.boxes.len());
    println!("s,drag,pressure_part,friction_part");
    let (start, mut steps, mut next) = (Instant::now(), 0., 0.);
    let mut iterations = 0;
    while end - flow.time_s() > 1e-9 * end {
        let step = flow.step(end - flow.time_s())?;
        steps += 1.;
        iterations += step.iterations.iter().sum::<usize>();
        if step.time_s >= next || step.time_s >= end {
            next += end / 20.;
            let load = flow.loads()[0];
            let unit = PI / 8.;
            let [pressure, friction] = [load.pressure_n[0], load.friction_n[0]].map(|f| f / unit);
            let drag = pressure + friction;
            println!("{:.3},{drag:.4},{pressure:.4},{friction:.4}", step.time_s);
        }
    }
    let seconds = start.elapsed().as_secs_f64();
    let speed = steps * flow.cell_count() as f64 / seconds / 1e6;
    eprintln!("{steps} steps in {seconds:.1} s, {speed:.2} million cells per second");
    eprintln!(
        "{:.1} pressure iterations per stage",
        iterations as f64 / (3. * steps)
    );
    let measured = 24. / reynolds * (1. + 0.15 * reynolds.powf(0.687));
    eprintln!("drag measured by others: {measured:.3}");
    Ok(())
}
