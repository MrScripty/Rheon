//! Hysing et al., Int. J. Numer. Meth. Fluids 60 (2009), test case 1.
//! https://doi.org/10.1002/fld.1934. A planar two-fluid benchmark on
//! four repeated planes. These are numerical benchmark materials.
use rheon::{
    Axis, GridGeometry, PressureSettings,
    voxel_material::{
        GeometricTank, MaterialPair, MaterialProperties, NoSlipWalls, PressureBackend,
        VoxelMaterialConfig, VoxelMaterialPhysics, VoxelMaterialSimulation,
    },
};
use std::f64::consts::PI;

const RADIUS: f64 = 0.25;
const PLANES: usize = 4;

// Circle area in a first-quadrant rectangle [0,x] × [0,y]. Grid lines
// through the center let every cell use the same quadrant by reflection.
fn corner(x: f64, y: f64) -> f64 {
    let x = x.min(RADIUS);
    let split = x.min((RADIUS * RADIUS - y * y).max(0.).sqrt());
    let integral = |u: f64| {
        0.5 * (u * (RADIUS * RADIUS - u * u).sqrt() + RADIUS * RADIUS * (u / RADIUS).asin())
    };
    split * y + integral(x) - integral(split)
}

fn liquid(n: usize, i: usize, j: usize) -> f64 {
    let bounds = |p: usize| {
        let h = 1. / n as f64;
        let k = if p < n / 2 { n / 2 - p - 1 } else { p - n / 2 };
        [k as f64 * h, (k + 1) as f64 * h]
    };
    let [x, xx] = bounds(i);
    let [y, yy] = bounds(j);
    if x * x + y * y >= RADIUS * RADIUS {
        return 1.;
    }
    if xx * xx + yy * yy <= RADIUS * RADIUS {
        return 0.;
    }
    let area = corner(xx, yy) - corner(x, yy) - corner(xx, y) + corner(x, y);
    (1. - area * (n * n) as f64).clamp(0., 1.)
}

#[derive(Debug)]
struct Moments {
    y: f64,
    speed: f64,
    area: f64,
}

// Cell centered quadrature over the gas. Average the two bracketing
// staggered velocities before weighting by occupied volume.
fn moments(tank: &GeometricTank) -> Moments {
    let state = tank.state();
    let grid = state.geometry();
    let [nx, ny, nz] = grid.counts();
    let h = grid.spacing()[0];
    let v = state.velocity(Axis::Y);
    let mut y = 0.;
    let mut speed = 0.;
    let mut gas = 0.;
    for (id, &f) in state.liquid_fraction().iter().enumerate() {
        let j = id / nx % ny;
        let bottom = id + nx * (id / (nx * ny));
        gas += 1. - f;
        y += (1. - f) * (j as f64 + 0.5) * h;
        speed += (1. - f) * 0.5 * (v[bottom] + v[bottom + nx]);
    }
    Moments {
        y: y / gas,
        speed: speed / gas,
        area: gas * h * h / nz as f64,
    }
}

// Length of the interpolated 50% contour on one of the identical planes.
// The reference case has a single bubble fully inside the box. Refuse a
// truncated or ambiguous contour instead of guessing its connectivity.
fn perimeter(f: &[f64], n: usize) -> Result<f64, &'static str> {
    let mut length = 0.;
    let xy = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]];
    for j in 0..2 * n {
        for i in 0..n {
            let k = i + j * n;
            if (i == 0 || i == n - 1 || j == 0 || j == 2 * n - 1) && f[k] <= 0.5 {
                return Err("bubble touched a boundary");
            }
            if i == n - 1 || j == 2 * n - 1 {
                continue;
            }
            let values = [f[k], f[k + 1], f[k + 1 + n], f[k + n]];
            let mut points = [[0_f64; 2]; 2];
            let mut count = 0;
            for a in 0..4 {
                let b = (a + 1) % 4;
                if (values[a] < 0.5) == (values[b] < 0.5) {
                    continue;
                }
                if count == 2 {
                    return Err("ambiguous interface in a contour cell");
                }
                let t = (0.5 - values[a]) / (values[b] - values[a]);
                points[count] = std::array::from_fn(|d| xy[a][d] + t * (xy[b][d] - xy[a][d]));
                count += 1;
            }
            if count == 2 {
                let [[x, y], [u, v]] = points;
                length += (u - x).hypot(v - y);
            }
        }
    }
    if length == 0. {
        return Err("no resolved bubble");
    }
    Ok(length / n as f64)
}

#[derive(Debug)]
struct ResultAtEnd {
    height: f64,
    peak_speed: f64,
    peak_time: f64,
    min_circularity: f64,
}

fn benchmark(
    n: usize,
    subdivisions: usize,
    substeps: bool,
) -> Result<ResultAtEnd, Box<dyn std::error::Error>> {
    let h = 1. / n as f64;
    let grid = GridGeometry::new([n as u64, 2 * n as u64, PLANES as u64], [h; 3], [0.; 3])?;
    let initial = (0..grid.cell_len())
        .map(|id| liquid(n, id % n, id / n % (2 * n)))
        .collect::<Vec<_>>();
    let pair = MaterialPair::new(
        MaterialProperties::new(1000., 10.)?,
        MaterialProperties::new(100., 1.)?,
    );
    let sim = VoxelMaterialSimulation::new_with_pressure_backend(
        grid,
        pair,
        &initial,
        VoxelMaterialConfig {
            pressure: PressureSettings {
                relative_residual: 1e-9,
                absolute_residual: 1e-14,
                divergence_limit: 1e-6,
                max_iterations: 1600,
            },
            gravity: [0., -0.98, 0.],
            memory_limit: 1 << 30,
        },
        VoxelMaterialPhysics {
            surface_tension_n_m: 24.5,
            no_slip_walls: NoSlipWalls([[false; 2], [true; 2], [false; 2]]),
            ..Default::default()
        },
        PressureBackend::Multigrid,
    )?;
    let mut tank = if substeps {
        GeometricTank::with_interface_substeps(sim)?
    } else {
        GeometricTank::new(sim)?
    };
    let mut obs = moments(&tank);
    let mut peak = (0., 0.);
    let mut minimum = (f64::INFINITY, 0.);
    let mut max_div = 0_f64;
    let mut max_error = 0_f64;
    let mut max_span = 0_f64;
    let mut attempts = 0;
    let dt = 3. * h * h / subdivisions as f64;
    println!(
        "s,steps,attempts,gas_area,y_center,rise_velocity,peak_velocity,peak_time,max_area_error,max_divergence,max_span_speed,circularity,min_circularity,min_time"
    );
    for tick in 0..=60 {
        let end = f64::from(tick) / 20.;
        while end - tank.state().time() > 1e-13 {
            let r = tank.step(dt.min(end - tank.state().time()), |_| false)?;
            attempts += r.attempts;
            max_div = max_div.max(r.projection.actual_divergence_max);
            obs = moments(&tank);
            if obs.speed > peak.0 {
                peak = (obs.speed, r.time);
            }
            max_span = tank
                .state()
                .velocity(Axis::Z)
                .iter()
                .fold(max_span, |s, w| s.max(w.abs()));
            max_error = max_error.max((obs.area - PI * RADIUS * RADIUS).abs());
        }
        if max_error > 1e-10 || max_span > 1e-7 || max_div > 1e-6 {
            return Err(format!(
                "at t={end} s area error={max_error:e}, spanwise speed={max_span:e}, divergence={max_div:e}"
            ).into());
        }
        let f = tank.state().liquid_fraction();
        if f.chunks_exact(2 * n * n)
            .any(|plane| plane != &f[..2 * n * n])
        {
            return Err("phase planes differ".into());
        }
        let circularity = 2. * (PI * obs.area).sqrt() / perimeter(f, n)?;
        if circularity < minimum.0 {
            minimum = (circularity, tank.state().time());
        }
        println!(
            "{},{},{attempts},{},{},{},{},{},{max_error},{max_div},{max_span},{circularity},{},{}",
            tank.state().time(),
            tank.state().generation(),
            obs.area,
            obs.y,
            obs.speed,
            peak.0,
            peak.1,
            minimum.0,
            minimum.1
        );
    }
    Ok(ResultAtEnd {
        height: obs.y,
        peak_speed: peak.0,
        peak_time: peak.1,
        min_circularity: minimum.0,
    })
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let substeps = args
        .first()
        .is_some_and(|arg| arg == "--interface-substeps");
    let [width, divisor] = &args[usize::from(substeps)..] else {
        return Err(
            "usage: voxel_rising_bubble [--interface-substeps] WIDTH_CELLS STEP_DIVISOR".into(),
        );
    };
    let n: usize = width.parse()?;
    let divisor: usize = divisor.parse()?;
    if !(12..=128).contains(&n) || !n.is_multiple_of(4) || !matches!(divisor, 1 | 2 | 4) {
        return Err("use a multiple of four from 12 to 128 and a divisor of 1, 2 or 4".into());
    }
    let r = benchmark(n, divisor, substeps)?;
    eprintln!(
        "height={} peak_speed={} peak_time={} min_circularity={}",
        r.height, r.peak_speed, r.peak_time, r.min_circularity
    );
    Ok(())
}

#[test]
fn circle_quadrature_and_contour_recover_the_initial_disk() {
    for n in [16, 24, 32, 40, 48, 64, 128] {
        let f = (0..2 * n * n)
            .map(|id| liquid(n, id % n, id / n))
            .collect::<Vec<_>>();
        let area = f.iter().map(|a| 1. - a).sum::<f64>() / (n * n) as f64;
        assert!((area - PI * RADIUS * RADIUS).abs() < 1e-13);
        let length = perimeter(&f, n).unwrap();
        assert!((length / (2. * PI * RADIUS) - 1.).abs() < 0.02);
    }
}

#[test]
#[ignore = "three seconds of two-phase flow, run in release"]
fn moderate_bubble_tracks_case_one() {
    for substeps in [false, true] {
        check_benchmark(substeps);
    }
}

#[cfg(test)]
fn check_benchmark(substeps: bool) {
    // Hysing et al., Table XII, first group. The thresholds here guard
    // the coarse-grid implementation and exceed the inter-group scatter.
    let r = benchmark(24, 1, substeps).unwrap();
    assert!((r.height - 1.0813).abs() < 0.015, "{r:?}");
    assert!((r.peak_speed - 0.2417).abs() < 0.006, "{r:?}");
    assert!((r.peak_time - 0.9213).abs() < 0.1, "{r:?}");
    assert!((r.min_circularity - 0.9013).abs() < 0.04, "{r:?}");
}
