//! Waves that a piston sends along a tank, against linear wave theory.
//! Run with `cargo run --release --features parallel --example voxel_waves -- 100 1 0.03`.
use rheon::{
    CollisionMesh, MeshPolicy, PressureSettings,
    voxel_material::{
        CrossingBodies, Inflow, MaterialPair, MomentumTransport, MovingCutTank, OpenFace,
        PressureBackend, RigidWallVelocity, StretchedGrid, VoxelMaterialConfig,
        VoxelMaterialPhysics,
    },
};
use std::{error::Error, f64::consts::TAU, time::Instant};

const GRAVITY: f64 = 9.81;
/// Still water in m.
const DEPTH: f64 = 0.3;
const LAYERS: u32 = 4;
/// Middle of the front of the piston and its thickness.
const FRONT: f64 = 0.1507;
const THICKNESS: f64 = 0.05;
/// Height of the piston, above all waves.
const TOP: f64 = 0.4033;
/// Equal voxels reach this far up. Wider ones continue to the open top.
const CORE_TOP: f64 = 0.45;
const OPEN_TOP: f64 = 1.;
/// Measured section and the tank behind it in wavelengths.
const SECTION: f64 = 4.;
const BEACH: f64 = 6.;
const GROWTH: f64 = 1.05;
/// Periods until the piston has its full stroke, and measured periods.
const RAMP: f64 = 2.;
const MEASURED: f64 = 2.;

/// Wave number of small waves with this angular frequency.
fn wave_number(omega: f64) -> f64 {
    let mut k = omega * omega / GRAVITY;
    for _ in 0..100 {
        k = 0.5 * k + 0.5 * omega * omega / (GRAVITY * (k * DEPTH).tanh());
    }
    k
}

fn block(lo: [f64; 3], hi: [f64; 3]) -> Result<CollisionMesh, Box<dyn Error>> {
    let vertices = (0..8)
        .map(|i| std::array::from_fn(|d| if i >> d & 1 == 0 { lo[d] } else { hi[d] }))
        .collect();
    let mut faces = Vec::new();
    for [a, b, c, d] in [
        [0, 2, 3, 1],
        [4, 5, 7, 6],
        [0, 1, 5, 4],
        [2, 6, 7, 3],
        [0, 4, 6, 2],
        [1, 3, 7, 5],
    ] {
        faces.extend([[a, b, c], [a, c, d]]);
    }
    let policy = MeshPolicy::TwoSidedSurface;
    Ok(CollisionMesh::new(vertices, faces, policy)?)
}

/// Height of the water in each column along the tank, averaged over its width.
fn surface(grid: &StretchedGrid, tank: &MovingCutTank) -> Vec<f64> {
    let [nx, ny, nz] = grid.counts();
    let planes = grid.planes_m(rheon::Axis::Y);
    let mut out = vec![0.; nx];
    for (row, f) in tank.state().liquid_fraction().chunks(nx).enumerate() {
        let y = row % ny;
        let share = (planes[y + 1] - planes[y]) / nz as f64;
        for (out, f) in out.iter_mut().zip(f) {
            *out += share * f;
        }
    }
    out
}

/// Least squares of `rows` · x = `values` for two unknowns.
fn fit(rows: &[[f64; 2]], values: &[f64]) -> [f64; 2] {
    let sum = |i: usize, j: usize| rows.iter().map(|r| r[i] * r[j]).sum::<f64>();
    let side = |i: usize| rows.iter().zip(values).map(|(r, v)| r[i] * v).sum::<f64>();
    let [a, b, c] = [sum(0, 0), sum(0, 1), sum(1, 1)];
    let [p, q] = [side(0), side(1)];
    let d = a * c - b * b;
    [(c * p - b * q) / d, (a * q - b * p) / d]
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let (args, backend) = match args.as_slice() {
        [args @ .., last] if last == "cuda" => (args, PressureBackend::CudaMultigrid),
        args => (args, PressureBackend::Multigrid),
    };
    let [cells, period, stroke] = args else {
        return Err("expected cells per metre, period in s, stroke in m and [cuda]".into());
    };
    let n = cells.parse::<u32>()?;
    let period = period.parse::<f64>()?;
    let stroke = stroke.parse::<f64>()?;
    if !((100..=400).contains(&n) && n.is_multiple_of(20))
        || !(0.6..=2.).contains(&period)
        || !(0.002..=0.08).contains(&stroke)
    {
        return Err("choose 100 to 400 cells/m in steps of 20, 0.6 to 2 s and 2 to 80 mm".into());
    }
    let h = 1. / f64::from(n);
    let omega = TAU / period;
    let k = wave_number(omega);
    let wavelength = TAU / k;
    let double = 2. * k * DEPTH;
    // Wave height over stroke, and the speed of the front of the waves.
    let ratio = 2. * (double.cosh() - 1.) / (double.sinh() + double);
    let group = 0.5 * omega / k * (1. + double / double.sinh());
    let section = FRONT + SECTION * wavelength;
    let core_end = (section / h).ceil() * h;
    let width = f64::from(LAYERS) * h;
    let grid = StretchedGrid::new(
        h,
        [[0., core_end], [0., CORE_TOP], [0., width]],
        [
            [0., core_end + BEACH * wavelength],
            [0., OPEN_TOP],
            [0., width],
        ],
        GROWTH,
    )?;
    let piston = block([FRONT - THICKNESS, -0.1, -width], [FRONT, TOP, 2. * width])?;
    // Air fills the space behind the piston.
    let middle = FRONT - 0.5 * THICKNESS;
    let [nx, ny, _] = grid.counts();
    let water = (0..grid.cell_len())
        .map(|i| {
            let center = grid.cell_center_m([i % nx, i / nx % ny, i / (nx * ny)]);
            center.map_or(0., |[x, y, _]| f64::from(u8::from(x > middle && y < DEPTH)))
        })
        .collect::<Vec<_>>();
    let mut physics = VoxelMaterialPhysics::default();
    physics.open_boundaries.0[1][1] = Some(OpenFace::Pressure {
        pressure_pa: 0.,
        inflow: Inflow {
            liquid_fraction: 0.,
            temperature_kelvin: 293.15,
        },
    });
    let mut tank = MovingCutTank::new_stretched(
        &grid,
        MaterialPair::water_air(),
        &water,
        VoxelMaterialConfig {
            gravity: [0., -GRAVITY, 0.],
            pressure: PressureSettings::for_flow(0.5 * stroke * omega, h),
            memory_limit: 12 << 30,
        },
        physics,
        backend,
        CrossingBodies {
            meshes: &[&piston],
            crossed: [[false; 2], [true, false], [true; 2]],
        },
    )?;
    tank.set_momentum_transport(MomentumTransport::LimitedLinear)?;
    // The last measured column has seen full waves for a period by then.
    let end = (section - FRONT) / group + (RAMP + 1. + MEASURED) * period;
    let speed = |t: f64| {
        let s = (t / (RAMP * period)).min(1.);
        0.5 * stroke * omega * s * s * (3. - 2. * s) * (omega * t).sin()
    };
    let columns = (0..nx)
        .filter_map(|i| Some((i, grid.cell_center_m([i, 0, 0])?[0])))
        .filter(|c| c.1 > FRONT + wavelength && c.1 < section)
        .collect::<Vec<_>>();
    let gauges = [1.5, 2.5, 3.5].map(|w| {
        let far = |c: &(usize, f64)| (c.1 - FRONT - w * wavelength).abs();
        let nearest = columns.iter().min_by(|a, b| far(a).total_cmp(&far(b)));
        nearest.map_or(0, |c| c.0)
    });
    println!("s,dt,retries,courant,piston_n_m,gauge1,gauge2,gauge3,iterations");
    let start = Instant::now();
    let longest = period / 200.;
    let mut request = 0.1 * longest;
    let mut waves = vec![[0.; 2]; nx];
    let mut work = 0.;
    let mut steps = 0;
    while end - tank.state().time() > 1e-9 {
        let t = tank.state().time();
        let motion = |dt: f64| RigidWallVelocity {
            translation_m_s: [speed(t + 0.5 * dt), 0., 0.],
            ..RigidWallVelocity::STATIONARY
        };
        let r = tank.step_up_to(request.min(end - t), motion, |_| false)?;
        request = r.next_dt(longest);
        steps += 1;
        let height = surface(&grid, &tank);
        // Fourier sums over whole periods.
        let from = end - MEASURED * period;
        let part = r.time.min(end) - (r.time - r.dt).max(from);
        let force = tank.body_loads()[0].total().force_n[0] / width;
        if part > 0. {
            work -= part * force * speed(r.time - 0.5 * r.dt);
            let (sin, cos) = (omega * r.time).sin_cos();
            for (sum, y) in waves.iter_mut().zip(&height) {
                sum[0] += part * (y - DEPTH) * cos;
                sum[1] += part * (y - DEPTH) * sin;
            }
        }
        let [a, b, c] = gauges.map(|i| 1e3 * (height[i] - DEPTH));
        println!(
            "{:.5},{:.3e},{},{:.3},{:.3},{a:.3},{b:.3},{c:.3},{}",
            r.time,
            r.dt,
            r.retries,
            r.endpoint_courant,
            force,
            r.projection.pressure.iterations
        );
    }
    let elapsed = start.elapsed().as_secs_f64();
    eprintln!(
        "{steps} steps in {elapsed:.1} s, {} voxels, {:.2} million cell steps/s",
        grid.cell_len(),
        f64::from(steps) * grid.cell_len() as f64 / elapsed / 1e6
    );
    // The wave cos(kx - wt + a) along the tank as cosine and sine in time.
    let scale = 2. / (MEASURED * period);
    let [cos, sin] = [0, 1].map(|j| {
        let values = columns.iter().map(|c| scale * waves[c.0][j]);
        values.collect::<Vec<_>>()
    });
    // A wave to the right and one to the left with the same wave number.
    // Return their amplitudes and what they leave over.
    let split = |k: f64| {
        let rows = columns.iter().map(|c| {
            let (s, c) = (k * c.1).sin_cos();
            [c, s]
        });
        let rows = rows.collect::<Vec<_>>();
        let [a, b] = fit(&rows, &cos);
        let [c, d] = fit(&rows, &sin);
        let rest = rows.iter().zip(cos.iter().zip(&sin)).map(|(r, (x, y))| {
            (a * r[0] + b * r[1] - x).powi(2) + (c * r[0] + d * r[1] - y).powi(2)
        });
        let right = 0.5 * (a + d).hypot(b - c);
        let left = 0.5 * (a - d).hypot(b + c);
        (right, left, rest.sum::<f64>())
    };
    let best = (0..=4000)
        .map(|i| k * (0.8 + 1e-4 * f64::from(i)))
        .min_by(|a, b| split(*a).2.total_cmp(&split(*b).2))
        .ok_or("no wave number")?;
    let (right, left, _) = split(best);
    let amplitude = |range: [f64; 2]| {
        let inside = columns.iter().zip(cos.iter().zip(&sin)).filter(|(c, _)| {
            let at = (c.1 - FRONT) / wavelength;
            at > range[0] && at <= range[1]
        });
        let squares = inside.map(|(_, (x, y))| x * x + y * y).collect::<Vec<_>>();
        (squares.iter().sum::<f64>() / squares.len() as f64).sqrt()
    };
    let height = ratio * stroke;
    eprintln!(
        "theory: height {:.2} mm, length {wavelength:.4} m",
        1e3 * height
    );
    eprintln!(
        "waves: height {:.2} mm ({:.3} of theory), length {:.4} m ({:.3}), reflected {:.1}%",
        2e3 * right,
        2. * right / height,
        TAU / best,
        k / best,
        100. * left / right
    );
    // The waves carry the work of the piston away.
    let density = MaterialPair::water_air().liquid().density();
    eprintln!(
        "piston: {:.3} W/m, theory {:.3} W/m",
        work / (MEASURED * period),
        density * GRAVITY * height * height / 8. * group
    );
    for w in [1., 2., 3.] {
        eprintln!(
            "height from {w} to {} lengths: {:.2} mm",
            w + 1.,
            2e3 * amplitude([w, w + 1.])
        );
    }
    Ok(())
}
