//! Collapse of a water column on a dry floor against measurements.
//! J. C. Martin and W. J. Moyce, Phil. Trans. R. Soc. Lond. A 244 (1952),
//! 312–324, https://www.jstor.org/stable/91519, tables 2 and 6.
//! Run with `cargo run --release --features parallel --example voxel_dam_break -- 16`.
//!
//! The column is a = 2¼ in wide and 2a high, and collapses along one axis.
//! Z is the surge front over a, T = t √(2g/a), H the height at the wall over
//! 2a and τ = t √(g/a). The experiment could not record the start of the
//! motion. Its times for the front were shifted to agree at Z = 1.44, so the
//! computed times are shifted in the same way.
use rheon::{
    GridGeometry, PressureSettings,
    voxel_flow::{FlowEnd, FlowGrid, FlowSettings, FlowSurface, VoxelFlow},
    voxel_material::{
        GeometricTank, MaterialPair, NoSlipWalls, PressureBackend, VoxelMaterialConfig,
        VoxelMaterialPhysics, VoxelMaterialSimulation,
    },
};
use std::{error::Error, time::Instant};

const WIDTH: f64 = 2.25 * 0.0254;
const GRAVITY: f64 = 9.81;
const LENGTH: usize = 10;
const HEIGHT: usize = 3;
const PLANES: usize = 4;
const ALIGNED: (f64, f64) = (1.44, 1.19);

/// Z, mean T, and the smallest and largest T of the runs with a = 2¼ in.
const FRONT: [[f64; 4]; 18] = [
    [1.11, 0.41, 0.30, 0.48],
    [1.22, 0.84, 0.75, 0.91],
    [1.44, 1.19, 1.19, 1.19],
    [1.67, 1.43, 1.39, 1.44],
    [1.89, 1.63, 1.57, 1.67],
    [2.11, 1.83, 1.75, 1.88],
    [2.33, 1.98, 1.90, 2.02],
    [2.56, 2.20, 2.04, 2.29],
    [2.78, 2.32, 2.21, 2.39],
    [3.00, 2.51, 2.38, 2.66],
    [3.22, 2.65, 2.53, 2.74],
    [3.44, 2.83, 2.69, 2.93],
    [3.67, 2.97, 2.86, 3.08],
    [4.11, 3.33, 3.13, 3.46],
    [5.00, 4.02, 3.90, 4.09],
    [5.89, 4.44, 4.37, 4.50],
    [7.00, 5.09, 5.01, 5.16],
    [8.00, 5.69, 5.60, 5.76],
];

/// H and mean τ, measured from the current that released the diaphragm.
/// The motion began at or before τ = 0.16.
const COLUMN: [[f64; 2]; 13] = [
    [0.94, 0.56],
    [0.89, 0.77],
    [0.83, 0.93],
    [0.78, 1.08],
    [0.72, 1.28],
    [0.67, 1.46],
    [0.61, 1.66],
    [0.56, 1.84],
    [0.50, 2.00],
    [0.44, 2.21],
    [0.39, 2.45],
    [0.33, 2.70],
    [0.28, 3.06],
];

/// One accepted time with the front and the height at the wall.
#[derive(Clone, Copy, Debug)]
struct Sample {
    time: f64,
    front: f64,
    height: f64,
}

/// Front of the layer attached to the wall, from the 50% contour in the
/// lowest voxels, and the water height in the column beside the wall.
/// A tongue thinner than half a voxel is not counted.
fn sample(tank: &GeometricTank, n: usize) -> Sample {
    let state = tank.state();
    let f = state.liquid_fraction();
    measure(state.time(), n, |i, j| f[i + j * LENGTH * n])
}

fn measure(time: f64, n: usize, f: impl Fn(usize, usize) -> f64) -> Sample {
    // Follow the connected layer from the wall to its 50% contour.
    let mut front = 0.;
    let mut last = 1.;
    for i in 0..LENGTH * n {
        let value = f(i, 0);
        if value < 0.5 {
            front = i as f64 - 0.5 + (last - 0.5) / (last - value);
            break;
        }
        last = value;
        front = i as f64 + 1.;
    }
    let height = (0..HEIGHT * n).map(|j| f(0, j)).sum::<f64>();
    Sample {
        time,
        front: front.max(0.) / n as f64,
        height: height / (2 * n) as f64,
    }
}

/// Time of the first crossing of `level`, linear between samples.
fn crossing(samples: &[Sample], level: f64, value: impl Fn(&Sample) -> f64) -> Option<f64> {
    samples.windows(2).find_map(|w| {
        let [a, b] = [value(&w[0]), value(&w[1])];
        ((a < level) != (b < level) && a != b)
            .then(|| w[0].time + (level - a) / (b - a) * (w[1].time - w[0].time))
    })
}

struct Run {
    samples: Vec<Sample>,
    volume_error: f64,
}

fn collapse(n: usize, floor: bool, backend: PressureBackend) -> Result<Run, Box<dyn Error>> {
    let h = WIDTH / n as f64;
    let counts = [LENGTH * n, HEIGHT * n, PLANES];
    let grid = GridGeometry::new(counts.map(|n| n as u64), [h; 3], [0.; 3])?;
    let initial = (0..grid.cell_len())
        .map(|id| {
            let (i, j) = (id % counts[0], id / counts[0] % counts[1]);
            f64::from(u8::from(i < n && j < 2 * n))
        })
        .collect::<Vec<_>>();
    let volume = initial.iter().sum::<f64>();
    let sim = VoxelMaterialSimulation::new_with_pressure_backend(
        grid,
        MaterialPair::water_air(),
        &initial,
        VoxelMaterialConfig {
            pressure: PressureSettings {
                relative_residual: 1e-9,
                absolute_residual: 1e-14,
                divergence_limit: 1e-5,
                max_iterations: 1600,
            },
            gravity: [0., -GRAVITY, 0.],
            memory_limit: 4 << 30,
        },
        VoxelMaterialPhysics {
            no_slip_walls: NoSlipWalls([[false; 2], [floor, false], [false; 2]]),
            ..Default::default()
        },
        backend,
    )?;
    let mut tank = GeometricTank::with_interface_substeps(sim)?;
    let mut samples = vec![sample(&tank, n)];
    // The front moves at up to about twice √(2 g a).
    let limit = 0.2 * h / (2. * GRAVITY * WIDTH).sqrt();
    let mut volume_error = 0f64;
    while samples.last().is_some_and(|s| s.front < 8.1) && tank.state().time() < 0.6 {
        tank.step(limit, |_| false)?;
        samples.push(sample(&tank, n));
        let now = tank.state().liquid_fraction().iter().sum::<f64>();
        volume_error = volume_error.max((now / volume - 1.).abs());
    }
    Ok(Run {
        samples,
        volume_error,
    })
}

/// The same case in the solver for flows on nested boxes, with Z up.
fn collapse_flow(n: usize, cuda: bool) -> Result<Run, Box<dyn Error>> {
    let h = WIDTH / n as f64;
    let grid = FlowGrid {
        origin_m: [0.; 3],
        spacing_m: h,
        counts: [LENGTH * n, PLANES, HEIGHT * n],
        boxes: Vec::new(),
        ends: [[FlowEnd::Slip; 2]; 3],
    };
    let settings = FlowSettings {
        surface: Some(FlowSurface::new(0.)),
        ..FlowSettings::new((2. * GRAVITY * WIDTH).sqrt(), 1000., 1e-6)
    };
    let mut flow = VoxelFlow::new(&grid, &[], settings, 4 << 30)?;
    flow.fill(|[x, _, z]| x <= WIDTH && z <= 2. * WIDTH)?;
    if cuda {
        flow.use_cuda()?;
    }
    let look = |flow: &VoxelFlow| {
        let at = |v: usize| (v as f64 + 0.5) * h;
        measure(flow.time_s(), n, |i, j| {
            flow.water_at([at(i), at(0), at(j)]).unwrap_or(0.)
        })
    };
    let volume = flow.water_m3();
    let mut samples = vec![look(&flow)];
    let mut volume_error = 0f64;
    while samples.last().is_some_and(|s| s.front < 8.1) && flow.time_s() < 0.6 {
        flow.step(1.)?;
        flow.fetch()?;
        samples.push(look(&flow));
        volume_error = volume_error.max((flow.water_m3() / volume - 1.).abs());
    }
    Ok(Run {
        samples,
        volume_error,
    })
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let (cells, rest) = args
        .split_first()
        .ok_or("expected cells per column width")?;
    let n = cells.parse::<usize>()?;
    if !(8..=100).contains(&n) {
        return Err("choose 8 to 100 cells per column width".into());
    }
    let (mut floor, mut boxes, mut cuda) = (false, false, false);
    let mut backend = PressureBackend::Multigrid;
    for arg in rest {
        match arg.as_str() {
            "no-slip" => floor = true,
            "flow" => boxes = true,
            "flow-cuda" => (boxes, cuda) = (true, true),
            "cuda-mg" => backend = PressureBackend::CudaMultigrid,
            _ => return Err("options are flow, flow-cuda, no-slip and cuda-mg".into()),
        }
    }
    let start = Instant::now();
    let run = if boxes {
        collapse_flow(n, cuda)?
    } else {
        collapse(n, floor, backend)?
    };
    let elapsed = start.elapsed().as_secs_f64();
    let scale = (GRAVITY / WIDTH).sqrt();
    let front = |z| crossing(&run.samples, z, |s| s.front).map(|t| t * scale * 2f64.sqrt());
    let shift = ALIGNED.1 - front(ALIGNED.0).ok_or("the front never reached Z = 1.44")?;
    println!("Z,T_computed,T_measured,T_low,T_high");
    for [z, mean, low, high] in FRONT {
        let t = front(z).map_or(f64::NAN, |t| t + shift);
        println!("{z:.2},{t:.3},{mean:.2},{low:.2},{high:.2}");
    }
    println!("H,tau_computed,tau_measured");
    for [level, tau] in COLUMN {
        let t = crossing(&run.samples, level, |s| s.height).map_or(f64::NAN, |t| t * scale);
        println!("{level:.2},{t:.3},{tau:.2}");
    }
    eprintln!(
        "{} steps in {elapsed:.1} s, front time shift {shift:.3}, largest water volume error {:.1e}",
        run.samples.len() - 1,
        run.volume_error
    );
    Ok(())
}

#[test]
#[ignore = "one minute of two-phase flow, run in release"]
fn a_coarse_column_follows_the_measurements() {
    let run = collapse(16, false, PressureBackend::Multigrid).unwrap();
    assert!(run.volume_error < 1e-13);
    let scale = (GRAVITY / WIDTH).sqrt();
    let front = |z| crossing(&run.samples, z, |s| s.front).unwrap() * scale * 2f64.sqrt();
    let shift = ALIGNED.1 - front(ALIGNED.0);
    for [z, mean, ..] in FRONT.into_iter().filter(|row| row[0] > ALIGNED.0) {
        let t = front(z) + shift;
        assert!((t - mean).abs() < 0.05 * mean, "Z={z}: {t} against {mean}");
    }
    for [level, mean] in COLUMN {
        let t = crossing(&run.samples, level, |s| s.height).unwrap() * scale;
        assert!(
            (t - mean).abs() < 0.06 * mean,
            "H={level}: {t} against {mean}"
        );
    }
}
