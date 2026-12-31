//! Waves that run past a round pile on the sea floor, such as the foundation
//! of a wind turbine, against diffraction theory.
//! Run with `cargo run --release --features parallel --example voxel_pile -- 16 0.5 0.03`.
use rheon::{
    Axis, CollisionMesh, MeshPolicy, PressureSettings,
    voxel_material::{
        CrossingBodies, Inflow, MaterialPair, MomentumTransport, MovingCutTank, OpenFace,
        PressureBackend, RegularWave, RigidWallVelocity, Stream, StretchedGrid,
        VoxelMaterialConfig, VoxelMaterialPhysics, WaveSettings,
    },
};
use std::{
    error::Error,
    f64::consts::{PI, TAU},
    sync::Arc,
    time::Instant,
};

const GRAVITY: f64 = 9.81;
/// All lengths in m. The surface at rest is at z = 0.
const DEPTH: f64 = 0.5;
const RADIUS: f64 = 0.125;
const OPEN_TOP: f64 = 0.75;
const SIDES: u32 = 96;
/// Equal voxels before, behind and beside the pile in wavelengths, and the
/// growing ones behind and beside it.
const BEFORE: f64 = 1.;
const BEHIND: f64 = 0.5;
const BEACH: f64 = 4.;
const BESIDE: f64 = 2.;
const GROWTH: f64 = 1.08;
/// Periods in all and at the end that count.
const PERIODS: f64 = 8.;
const MEASURED: f64 = 3.;

/// Upright cylinder at the origin, from below the floor.
fn pile(top: f64) -> Result<CollisionMesh, Box<dyn Error>> {
    let mut points = Vec::new();
    for z in [-DEPTH - 0.2, top] {
        points.push([0., 0., z]);
        for i in 0..SIDES {
            // Keep the corners off the plane of symmetry. The polygon has the
            // area of the circle.
            let step = TAU / f64::from(SIDES);
            let (sin, cos) = ((f64::from(i) + 0.5) * step).sin_cos();
            let radius = RADIUS * (step / step.sin()).sqrt();
            points.push([radius * cos, radius * sin, z]);
        }
    }
    let n = SIDES;
    let mut faces = Vec::new();
    for i in 0..n {
        let [a, b] = [1 + i, 1 + (i + 1) % n];
        let [c, d] = [a + n + 1, b + n + 1];
        faces.extend(
            [[0, b, a], [n + 1, c, d], [a, b, d], [a, d, c]].map(|f| f.map(|i| i as usize)),
        );
    }
    let policy = MeshPolicy::TwoSidedSurface;
    Ok(CollisionMesh::new(points, faces, policy)?)
}

/// Bessel functions J and Y of order `n` for x > 0 from their integrals.
fn bessel(n: i32, x: f64) -> [f64; 2] {
    const PARTS: i32 = 20_000;
    let n = f64::from(n);
    let even = if n % 2. == 0. { 1. } else { -1. };
    let mean = |f: &dyn Fn(f64) -> f64, end: f64| {
        let step = end / f64::from(PARTS);
        let points = (0..PARTS).map(|i| f((f64::from(i) + 0.5) * step));
        points.sum::<f64>() * step / PI
    };
    let j = mean(&|t| (n * t - x * t.sin()).cos(), PI);
    let near = mean(&|t| (x * t.sin() - n * t).sin(), PI);
    let far = mean(
        &|t| ((n * t).exp() + even * (-n * t).exp()) * (-x * t.sinh()).exp(),
        12.,
    );
    [j, near - far]
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let (args, backend) = match args.as_slice() {
        [args @ .., last] if last == "cuda" => (args, PressureBackend::CudaMultigrid),
        args => (args, PressureBackend::Multigrid),
    };
    let [cells, size, steepness] = args else {
        return Err("expected cells per diameter, radius times wave number, height over length of the waves and [cuda]".into());
    };
    let n = cells.parse::<u32>()?;
    let size = size.parse::<f64>()?;
    let steepness = steepness.parse::<f64>()?;
    if !(8..=64).contains(&n)
        || !n.is_multiple_of(4)
        || !(0.3..=1.5).contains(&size)
        || !(0.005..=0.1).contains(&steepness)
    {
        return Err("choose 8 to 64 cells in steps of 4, 0.3 to 1.5 and 0.005 to 0.1".into());
    }
    let h = 2. * RADIUS / f64::from(n);
    let k = size / RADIUS;
    let length = TAU / k;
    let height = steepness * length;
    let omega = (GRAVITY * k * (k * DEPTH).tanh()).sqrt();
    let period = TAU / omega;
    let gravity = [0., 0., -GRAVITY];
    let wave = RegularWave::new(WaveSettings {
        height_m: height,
        period_s: period,
        depth_m: DEPTH,
        level_m: 0.,
        gravity_m_s2: gravity,
        direction: (Axis::X, true),
        current_m_s: 0.,
    })?;
    // The water can climb the pile by more than the height of a crest.
    let top = 1.3 * height + 0.503 * h;
    let round = |x: f64| (x / h).ceil() * h;
    let core = [
        [-round(BEFORE * length), round(BEHIND * length)],
        [0., round(3. * RADIUS)],
        [-DEPTH, round(top + 3. * h)],
    ];
    let domain = [
        [core[0][0], core[0][1] + BEACH * length],
        [0., core[1][1] + BESIDE * length],
        [-DEPTH, OPEN_TOP],
    ];
    let grid = StretchedGrid::new(h, core, domain, GROWTH)?;
    let [nx, ny, _] = grid.counts();
    let planes = [Axis::X, Axis::Y, Axis::Z].map(|a| grid.planes_m(a));
    let middle = |d: usize, i: usize| 0.5 * planes[d][i] + 0.5 * planes[d][i + 1];
    // The waves already fill the tank.
    let water = (0..grid.cell_len())
        .map(|i| {
            let k = i / (nx * ny);
            let level = wave.level_m(0., [middle(0, i % nx), 0., 0.]);
            let [low, high] = [planes[2][k], planes[2][k + 1]];
            ((level - low) / (high - low)).clamp(0., 1.)
        })
        .collect::<Vec<_>>();
    let air = Inflow {
        liquid_fraction: 0.,
        temperature_kelvin: 293.15,
    };
    let open = Some(OpenFace::Pressure {
        pressure_pa: 0.,
        inflow: air,
    });
    let mut physics = VoxelMaterialPhysics::default();
    let inlet = OpenFace::VelocityInlet {
        speed_m_s: 1.,
        inflow: air,
    };
    physics.open_boundaries.0[0] = [Some(inlet), open];
    physics.open_boundaries.0[2][1] = open;
    let mut tank = MovingCutTank::new_stretched(
        &grid,
        MaterialPair::water_air(),
        &water,
        VoxelMaterialConfig {
            gravity,
            pressure: PressureSettings::for_flow(0.5 * height * omega, h),
            memory_limit: 12 << 30,
        },
        physics,
        backend,
        CrossingBodies {
            meshes: &[&pile(top)?],
            crossed: [[false; 2], [true, false], [true, false]],
        },
    )?;
    tank.set_momentum_transport(MomentumTransport::LimitedLinear)?;
    tank.set_outside_level(Some(0.))?;
    let wave = Arc::new(wave);
    tank.set_stream(Axis::X, false, wave.clone())?;
    let still = RigidWallVelocity::STATIONARY;
    tank.initialize_velocity(still, |axis, p| {
        let d = axis as usize;
        let point = std::array::from_fn(|c| {
            if c == d {
                planes[c][p[c]]
            } else {
                middle(c, p[c])
            }
        });
        wave.velocity_m_s(0., point)[d]
    })?;
    // The force on a pile in low waves after MacCamy and Fuchs. It acts at
    // some height over the floor.
    let [[j0, y0], [j1, y1]] = [0, 1].map(|n| bessel(n, size));
    let slope = (j0 - j1 / size).hypot(y0 - y1 / size);
    let density = MaterialPair::water_air().liquid().density();
    let theory = 2. * density * GRAVITY * height / (k * k) * (k * DEPTH).tanh() / slope;
    let arm = DEPTH - (0.5 * k * DEPTH).tanh() / k;
    println!("periods,dt,retries,courant,force_n,moment_n_m,friction_n,iterations");
    let start = Instant::now();
    let longest = period / 200.;
    let end = PERIODS * period;
    let mut request = 0.1 * longest;
    let mut sums = [[0.; 5]; 2];
    let mut steps = 0;
    while end - tank.state().time() > 1e-9 {
        let t = tank.state().time();
        let r = tank.step_up_to(request.min(end - t), |_| still, |_| false)?;
        request = r.next_dt(longest);
        steps += 1;
        // Both halves of the pile, and the moment about the floor.
        let load = tank.body_loads()[0];
        let total = load.total();
        let force = 2. * total.force_n[0];
        let moment = 2. * (total.torque_n_m[1] + DEPTH * total.force_n[0]);
        let part = r.time.min(end) - (r.time - r.dt).max(end - MEASURED * period);
        if part > 0. {
            let phase = omega * (r.time - 0.5 * r.dt);
            let ([s, c], [s2, c2]) = (phase.sin_cos().into(), (2. * phase).sin_cos().into());
            for (sums, value) in sums.iter_mut().zip([force, moment]) {
                for (sum, wave) in sums.iter_mut().zip([0.5, s, c, s2, c2]) {
                    *sum += 2. * part / (MEASURED * period) * value * wave;
                }
            }
        }
        println!(
            "{:.4},{:.3e},{},{:.3},{force:.3},{moment:.4},{:.4},{}",
            r.time / period,
            r.dt,
            r.retries,
            r.endpoint_courant,
            2. * load.viscosity.force_n[0],
            r.projection.pressure.iterations
        );
    }
    let elapsed = start.elapsed().as_secs_f64();
    eprintln!(
        "{steps} steps in {elapsed:.1} s, {} voxels, {:.2} million cell steps/s",
        grid.cell_len(),
        f64::from(steps) * grid.cell_len() as f64 / elapsed / 1e6
    );
    eprintln!(
        "waves: {:.1} mm high, {:.3} m long, {period:.3} s",
        1e3 * height,
        wave.length_m()
    );
    for ([mean, s, c, s2, c2], (name, theory)) in sums
        .into_iter()
        .zip([("force in N", theory), ("moment in N m", theory * arm)])
    {
        let first = s.hypot(c);
        eprintln!(
            "{name}: {first:.3}, theory {theory:.3} ({:.3}), twice the frequency {:.3}, mean {mean:.3}",
            first / theory,
            s2.hypot(c2)
        );
    }
    Ok(())
}
