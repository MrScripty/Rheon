//! A box that floats freely in waves from a piston, against measurements.
//! Run with `cargo run --release --features parallel --example voxel_float -- 100 0.04 11.4`.
use rheon::{
    CollisionMesh, MeshPolicy, PressureSettings,
    voxel_material::{
        CrossingBodies, ForceTorque, FreeBody, Inflow, MaterialPair, MomentumTransport,
        MovingCutTank, OpenFace, PressureBackend, RigidWallVelocity, StretchedGrid,
        VoxelMaterialConfig, VoxelMaterialPhysics,
    },
};
use std::{error::Error, f64::consts::TAU, time::Instant};

const GRAVITY: f64 = 9.81;
/// Still water in m.
const DEPTH: f64 = 0.4;
const PERIOD: f64 = 1.2;
const LAYERS: u32 = 4;
/// Middle of the front of the piston, its thickness and its height.
const FRONT: f64 = 0.2007;
const THICKNESS: f64 = 0.05;
const TOP: f64 = 0.5533;
/// The box, half immersed, with its middle this far from the piston.
const SIZE: [f64; 2] = [0.3, 0.2];
const DENSITY: f64 = 500.;
const START: f64 = 2.;
/// Moment of inertia of the box of the experiment by its width in kg m.
const INERTIA: f64 = 0.151 / 0.4;
/// Equal voxels reach this far. Wider ones continue to the open top and
/// along the tank.
const CORE: [f64; 2] = [4., 0.7];
const OPEN_TOP: f64 = 1.2;
/// Tank behind the equal voxels in wavelengths.
const BEACH: f64 = 6.;
const GROWTH: f64 = 1.05;
/// Time for the piston to reach its full stroke in periods.
const RAMP: f64 = 1.;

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

/// Swing from peak to peak at the period of the waves, and the drift per second,
/// in the two periods after `from`.
fn swing(path: &[[f64; 4]], column: usize, from: f64) -> [f64; 2] {
    // Integral of the values times `weight` over the periods `first..last`.
    let integral = |first: f64, last: f64, weight: &dyn Fn(f64) -> f64| {
        let [low, high] = [first, last].map(|n| from + n * PERIOD);
        path.windows(2)
            .map(|pair| {
                let [a, b] = [pair[0][0].max(low), pair[1][0].min(high)];
                let middle = 0.5 * (a + b);
                let share = (middle - pair[0][0]) / (pair[1][0] - pair[0][0]);
                let value = pair[0][column] + share * (pair[1][column] - pair[0][column]);
                (b - a).max(0.) * value * weight(middle)
            })
            .sum::<f64>()
    };
    let one = |_: f64| 1.;
    let drift = (integral(1., 2., &one) - integral(0., 1., &one)) / (PERIOD * PERIOD);
    let omega = TAU / PERIOD;
    let cos = integral(0., 2., &|t| (omega * (t - from)).cos()) / PERIOD;
    // A steady drift adds to the sine alone.
    let sin = integral(0., 2., &|t| (omega * (t - from)).sin()) / PERIOD + 2. * drift / omega;
    [2. * cos.hypot(sin), drift]
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let (args, backend) = match args.as_slice() {
        [args @ .., last] if last == "cuda" => (args, PressureBackend::CudaMultigrid),
        args => (args, PressureBackend::Multigrid),
    };
    let [cells, height, end] = args else {
        return Err("expected cells per metre, wave height in m, time in s and [cuda]".into());
    };
    let n = cells.parse::<u32>()?;
    let wave = height.parse::<f64>()?;
    let end = end.parse::<f64>()?;
    if !((60..=300).contains(&n) && n.is_multiple_of(20))
        || !(0.005..=0.1).contains(&wave)
        || !(0.1..=14.).contains(&end)
    {
        return Err("choose 60 to 300 cells/m in steps of 20, 5 to 100 mm and up to 14 s".into());
    }
    let h = 1. / f64::from(n);
    let omega = TAU / PERIOD;
    let k = wave_number(omega);
    let double = 2. * k * DEPTH;
    let stroke = wave * (double.sinh() + double) / (2. * (double.cosh() - 1.));
    let width = f64::from(LAYERS) * h;
    let grid = StretchedGrid::new(
        h,
        [[0., CORE[0]], [0., CORE[1]], [0., width]],
        [[0., CORE[0] + BEACH * TAU / k], [0., OPEN_TOP], [0., width]],
        GROWTH,
    )?;
    let piston = block([FRONT - THICKNESS, -0.1, -width], [FRONT, TOP, 2. * width])?;
    let middle = [FRONT + START, DEPTH];
    let [low, high] = [-0.5, 0.5].map(|s| [0, 1].map(|d| middle[d] + s * SIZE[d]));
    let float = block([low[0], low[1], -width], [high[0], high[1], 2. * width])?;
    // Only the part between the side walls has mass.
    let mass = DENSITY * SIZE[0] * SIZE[1] * width;
    let spin = INERTIA * width;
    let mut bodies = [
        None,
        Some(FreeBody {
            mass_kg: mass,
            center_m: [middle[0], middle[1], 0.5 * width],
            inertia_kg_m2: [[spin, 0., 0.], [0., spin, 0.], [0., 0., spin]],
            velocity_m_s: [0.; 3],
            angular_velocity_rad_s: [0.; 3],
            free_translation: [true, true, false],
            free_rotation: [false, false, true],
        }),
    ];
    // Air fills the space behind the piston.
    let behind = FRONT - 0.5 * THICKNESS;
    let [nx, ny, _] = grid.counts();
    let water = (0..grid.cell_len())
        .map(|i| {
            let center = grid.cell_center_m([i % nx, i / nx % ny, i / (nx * ny)]);
            center.map_or(0., |[x, y, _]| f64::from(u8::from(x > behind && y < DEPTH)))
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
            meshes: &[&piston, &float],
            crossed: [[false; 2], [true, false], [true; 2]],
        },
    )?;
    tank.set_momentum_transport(MomentumTransport::LimitedLinear)?;
    let speed = |t: f64| {
        let s = (t / (RAMP * PERIOD)).min(1.);
        0.5 * stroke * omega * s * s * (3. - 2. * s) * (omega * t).sin()
    };
    println!("s,dt,retries,courant,surge_m,heave_m,pitch_deg,iterations");
    let start = Instant::now();
    let longest = PERIOD / 240.;
    let mut request = 0.1 * longest;
    let mut pitch = 0.;
    let mut path: Vec<[f64; 4]> = Vec::new();
    while end - tank.state().time() > 1e-9 {
        let t = tank.state().time();
        // The pose turns with the speed at the start of the step.
        let turning = bodies[1].map_or(0., |b| b.angular_velocity_rad_s[2]);
        let r = tank.step_free_bodies_up_to(
            request.min(end - t),
            &mut bodies,
            |_, dt| RigidWallVelocity {
                translation_m_s: [speed(t + 0.5 * dt), 0., 0.],
                ..RigidWallVelocity::STATIONARY
            },
            |_, _, _| ForceTorque::default(),
            |_| false,
        )?;
        request = r.next_dt(longest);
        pitch += r.dt * turning;
        let center = bodies[1].map_or([0.; 3], |b| b.center_m);
        let row = [
            r.time,
            center[0] - middle[0],
            center[1] - middle[1],
            pitch.to_degrees(),
        ];
        path.push(row);
        println!(
            "{:.5},{:.3e},{},{:.3},{:.5},{:.5},{:.4},{}",
            row[0],
            r.dt,
            r.retries,
            r.endpoint_courant,
            row[1],
            row[2],
            row[3],
            r.projection.pressure.iterations
        );
    }
    let elapsed = start.elapsed().as_secs_f64();
    eprintln!(
        "{} steps in {elapsed:.1} s, {} voxels, {:.2} million cell steps/s",
        path.len(),
        grid.cell_len(),
        path.len() as f64 * grid.cell_len() as f64 / elapsed / 1e6
    );
    // Motion at the period of the waves, over two periods at a time.
    let mut from = 3. * PERIOD;
    while from + 2. * PERIOD <= end + 1e-9 {
        let [surge, heave, pitch] = [1, 2, 3].map(|column| swing(&path, column, from));
        eprintln!(
            "{from:.1} to {:.1} s: surge {:.1} mm, heave {:.1} mm, pitch {:.2} degrees, drift {:.1} mm/s",
            from + 2. * PERIOD,
            1e3 * surge[0],
            1e3 * heave[0],
            pitch[0],
            1e3 * surge[1]
        );
        from += 2. * PERIOD;
    }
    Ok(())
}
