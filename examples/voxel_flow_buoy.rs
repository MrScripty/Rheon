//! A half-submerged sphere that heaves in waves, compared with linear theory.
//! Run with `cargo run --release --features parallel,cuda --example voxel_flow_buoy -- 32 1.5 cuda`.
use rheon::{
    CollisionMesh, MeshPolicy,
    voxel_flow::{
        FlowEnd, FlowGrid, FlowMass, FlowSea, FlowSettings, FlowSurface, FlowWave, VoxelFlow,
    },
};
use std::{
    error::Error,
    f64::consts::{PI, TAU},
    time::Instant,
};

const DIAMETER: f64 = 0.3;
const DENSITY: f64 = 998.2;
const GRAVITY: f64 = 9.82;
const DEPTH: f64 = 0.9;
/// Height of the waves over their length.
const STEEP: f64 = 0.02;
/// Periods until the measurement, and of it.
const START: u32 = 9;
const MEASURE: u32 = 3;
/// Length of the waves in m and heave of the sphere over the height of the
/// waves in linear theory. The mass and the damping of the water are those of
/// Hulme (J. Fluid Mech. 121, 1982). The force of the waves follows from the
/// damping (Haskind).
const LINEAR: [[f64; 2]; 4] = [[0.9, 1.863], [1.2, 1.447], [1.5, 1.213], [2., 1.091]];

fn sphere() -> Result<CollisionMesh, Box<dyn Error>> {
    const PARTS: usize = 96;
    const RINGS: usize = 48;
    let mut points = vec![[0., 0., -0.5 * DIAMETER], [0., 0., 0.5 * DIAMETER]];
    for r in 1..RINGS {
        let (out, up) = (PI * r as f64 / RINGS as f64).sin_cos();
        for p in 0..PARTS {
            let (sin, cos) = (TAU * p as f64 / PARTS as f64).sin_cos();
            points.push([out * cos, out * sin, -up].map(|v| 0.5 * DIAMETER * v));
        }
    }
    let at = |ring: usize, p: usize| 2 + ring * PARTS + p % PARTS;
    let mut faces = Vec::new();
    for p in 0..PARTS {
        faces.extend([[0, at(0, p + 1), at(0, p)]]);
        faces.extend([[1, at(RINGS - 2, p), at(RINGS - 2, p + 1)]]);
        for r in 0..RINGS - 2 {
            let [a, b, c, d] = [at(r, p), at(r, p + 1), at(r + 1, p + 1), at(r + 1, p)];
            faces.extend([[a, b, c], [a, c, d]]);
        }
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
    let [cells, length] = args else {
        return Err("expected cells per diameter, length of the waves in m and [cuda]".into());
    };
    let (n, length) = (cells.parse::<u32>()?, length.parse::<f64>()?);
    let linear = LINEAR.iter().find(|[l, _]| *l == length);
    let Some([_, linear]) = linear.filter(|_| n.is_power_of_two() && (8..=64).contains(&n)) else {
        return Err("choose 8, 16, 32 or 64 cells and waves of 0.9, 1.2, 1.5 or 2 m".into());
    };
    // Cubes of a quarter of the diameter, then smaller ones near the surface.
    let first = 0.25 * DIAMETER;
    let zone = 1.5 * length;
    let half = ((0.5 * length + DIAMETER + zone) / first).ceil() * first;
    let size = [2. * half, 2. * half, DEPTH + 6. * first];
    let mut grid = FlowGrid {
        origin_m: [-half, -half, -DEPTH],
        spacing_m: first,
        counts: size.map(|v| (v / first).round() as usize),
        boxes: Vec::new(),
        ends: [[FlowEnd::Slip; 2]; 3],
    };
    let mut parent = 0;
    for k in 0..(n / 4).ilog2() {
        let part = 1. / f64::from(1 << k);
        let side = if k == 0 { half } else { 0.19 + 1.2 * part };
        let high = 0.19 + 0.2 * part;
        parent = grid.refine(parent, [[-side, side], [-side, side], [-high - 0.05, high]])?;
    }
    let settings = FlowSettings {
        surface: Some(FlowSurface {
            gravity_m_s2: GRAVITY,
            ..FlowSurface::new(0.)
        }),
        ..FlowSettings::new(1., DENSITY, 1e-6)
    };
    let mesh = sphere()?;
    let mut flow = VoxelFlow::with_moving(&grid, &[], &[&mesh], settings, 8 << 30)?;
    let wave = FlowWave {
        amplitude_m: 0.5 * STEEP * length,
        length_m: length,
        heading_rad: 0.,
        phase_rad: 0.,
    };
    flow.set_sea(&FlowSea {
        waves: vec![wave],
        zones_m: [[zone; 2]; 2],
    })?;
    let mass = FlowMass {
        // The sphere only heaves.
        free: [false, false, true, false, false, false],
        ..FlowMass::solid(&mesh, 0.5 * DENSITY)
    };
    flow.release(0, mass)?;
    if cuda {
        flow.use_cuda()?;
    }
    let period = wave.period_s(GRAVITY, DEPTH);
    eprintln!("{} cells, period {period:.3} s", flow.cell_count());
    println!("periods,dt,iterations,heave,force");
    let start = Instant::now();
    let (mut steps, mut sums) = (0, [[0f64; 3]; (START + MEASURE) as usize]);
    while flow.time_s() < f64::from(START + MEASURE) * period * (1. - 1e-9) {
        let step = flow.step(period / 100.)?;
        steps += 1;
        let heave = flow.pose(0).ok_or("the sphere is missing")?.place_m[2] / wave.amplitude_m;
        let at = step.time_s / period;
        let (sin, cos) = (TAU * at).sin_cos();
        if let Some(sum) = sums.get_mut(at as usize) {
            sum[0] += step.dt_s * heave * cos;
            sum[1] += step.dt_s * heave * sin;
            sum[2] += step.dt_s * heave;
        }
        println!(
            "{at:.4},{:.3e},{},{heave:.4},{:.4}",
            step.dt_s,
            step.iterations[0],
            flow.loads()[0].force_n()[2]
        );
    }
    let elapsed = start.elapsed().as_secs_f64();
    eprintln!(
        "{steps} steps in {elapsed:.1} s, {:.1} million cell steps/s",
        f64::from(steps) * flow.cell_count() as f64 / elapsed / 1e6
    );
    for (k, [cos, sin, mean]) in sums.into_iter().enumerate() {
        eprintln!(
            "period {}: heave {:.3} of the height of the waves, in linear theory {linear}, {:.1} degrees late, mean {:.3}",
            k + 1,
            2. * cos.hypot(sin) / period,
            sin.atan2(cos).to_degrees(),
            mean / period
        );
    }
    Ok(())
}
