//! Water that flows over a dam with a standard ogee crest.
//! Run with `cargo run --release --features parallel --example voxel_spillway -- 20 1 30`.
use rheon::{
    Axis, CollisionMesh, GridGeometry, MeshPolicy, PressureSettings,
    voxel_material::{
        CrossingBodies, Inflow, MaterialPair, MaterialProperties, MomentumTransport, MovingCutTank,
        OpenFace, PressureBackend, RigidWallVelocity, VoxelMaterialConfig, VoxelMaterialPhysics,
    },
};
use std::{error::Error, time::Instant};

/// Head of still water over the crest in m that the shape is made for. All
/// lengths below are in units of it. The crest is at the origin.
const DESIGN: f64 = 0.3;
/// Height of the dam.
const DAM: f64 = 1.5;
/// Ends of the tank along the stream.
const ENDS: [f64; 2] = [-3., 2.6];
/// Voxels across the slice of the dam in the tank.
const ACROSS: usize = 4;
const GRAVITY: f64 = 9.81;
const DENSITY: f64 = 998.;
const AIR: f64 = 1.2;
/// Surface of the water outside behind the dam, below the floor of the tank.
const TAILWATER: f64 = -DAM - 1.;

/// Shape of the crest for a vertical front: a quarter of an ellipse up to the
/// highest point, and the path of a free jet behind it.
fn surface(x: f64) -> f64 {
    if x < 0. {
        0.167 * ((1. - (x / 0.28).powi(2)).max(0.).sqrt() - 1.)
    } else {
        -0.5 * x.powf(1.85)
    }
}

/// The dam continues below the floor and beyond both sides of the slice.
fn dam(width: f64) -> Result<CollisionMesh, Box<dyn Error>> {
    const FRONT: usize = 32;
    const BACK: usize = 96;
    let foot = DAM + 0.4;
    let toe = (2. * foot).powf(1. / 1.85);
    let mut profile = vec![[-0.28, -foot]];
    // Even angles along the ellipse.
    profile.extend((0..FRONT).map(|i| {
        let angle = std::f64::consts::FRAC_PI_2 * i as f64 / FRONT as f64;
        [-0.28 * angle.cos(), 0.167 * (angle.sin() - 1.)]
    }));
    profile.extend((0..=BACK).map(|i| {
        let x = toe * i as f64 / BACK as f64;
        [x, surface(x)]
    }));
    let n = profile.len();
    let mut vertices = Vec::new();
    for y in [-width, 2. * width] {
        vertices.extend(profile.iter().map(|&[x, z]| [x * DESIGN, y, z * DESIGN]));
    }
    // The profile runs clockwise as seen from the side at negative y.
    let mut faces = Vec::new();
    for a in 0..n {
        let b = (a + 1) % n;
        faces.extend([[a, b, b + n], [a, b + n, a + n]]);
        if a > 0 && b > 0 {
            faces.extend([[0, b, a], [n, a + n, b + n]]);
        }
    }
    Ok(CollisionMesh::new(
        vertices,
        faces,
        MeshPolicy::TwoSidedSurface,
    )?)
}

/// Flow per width over the root of 2 g H³ for a head H over the crest, in
/// design heads. After Stilmant et al. (2022).
fn theory(head: f64) -> f64 {
    let b = 1. + 8. * head;
    let angle = ((1. - 6. * head) / b.powf(1.5)).acos() / 3.;
    let d = 2. / 3. * (b.sqrt() * angle.cos() - 1.);
    2. / 3_f64.powf(1.5) * (d * d + d + 1.).sqrt() * (2. * d + 1.) / (d + 1.).powi(2)
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let (args, backend) = match args.as_slice() {
        [args @ .., last] if last == "cuda" => (args, PressureBackend::CudaMultigrid),
        args => (args, PressureBackend::Multigrid),
    };
    let [cells, level, duration] = args else {
        return Err(
            "expected voxels per design head, level of the reservoir over the crest in \
                    design heads, duration over the root of design head / gravity, [cuda]"
                .into(),
        );
    };
    let n = cells.parse::<usize>()?;
    let [level, duration] = [level.parse::<f64>()?, duration.parse::<f64>()?];
    if !(8..=100).contains(&n) || !(0.2..=1.6).contains(&level) || !(1. ..=500.).contains(&duration)
    {
        return Err(
            "choose 8 to 100 voxels, a level of 0.2 to 1.6 and a duration of 1 to 500".into(),
        );
    }
    let h = DESIGN / n as f64;
    let top = level + 0.35;
    let count = |x: f64| (x * n as f64 - 1e-9).ceil() as u64;
    let counts = [count(ENDS[1] - ENDS[0]), ACROSS as u64, count(DAM + top)];
    let origin = [ENDS[0] * DESIGN, 0., -DAM * DESIGN];
    let grid = GridGeometry::new(counts, [h; 3], origin)?;
    let width = ACROSS as f64 * h;
    let counts = grid.counts();
    let initial = (0..grid.cell_len())
        .map(|i| {
            let [i, k] = [i % counts[0], i / (counts[0] * counts[1])];
            // The dam holds the reservoir back up to its crest.
            let below = (level + DAM) * n as f64 - k as f64;
            if (i as f64 + 0.5) / n as f64 + ENDS[0] < 0. {
                below.clamp(0., 1.)
            } else {
                0.
            }
        })
        .collect::<Vec<_>>();
    let open = |pressure_pa, liquid_fraction| {
        Some(OpenFace::Pressure {
            pressure_pa,
            inflow: Inflow {
                liquid_fraction,
                temperature_kelvin: 293.15,
            },
        })
    };
    let mut physics = VoxelMaterialPhysics::default();
    // The same air lies over both levels. It weighs more on the lower one.
    let weight = AIR * GRAVITY * (level - TAILWATER) * DESIGN;
    physics.open_boundaries.0[0] = [open(0., 1.), open(weight, 0.)];
    let speed = (2. * GRAVITY * (level + DAM) * DESIGN).sqrt();
    let mesh = dam(width)?;
    let mut tank = MovingCutTank::new_with_crossing_bodies(
        grid.clone(),
        MaterialPair::new(
            MaterialProperties::new(DENSITY, 1.0e-3)?,
            MaterialProperties::new(AIR, 1.8e-5)?,
        ),
        &initial,
        VoxelMaterialConfig {
            gravity: [0., 0., -GRAVITY],
            pressure: PressureSettings::for_flow(speed, h),
            memory_limit: 12 << 30,
        },
        physics,
        backend,
        CrossingBodies {
            meshes: &[&mesh],
            crossed: [[false; 2], [true; 2], [true, false]],
        },
    )?;
    tank.set_momentum_transport(MomentumTransport::LimitedLinear)?;
    // A lake before the dam, and air behind it.
    tank.set_outside_level_at(Axis::X, false, Some(level * DESIGN))?;
    tank.set_outside_level_at(Axis::X, true, Some(TAILWATER * DESIGN))?;
    let unit = (DESIGN / GRAVITY).sqrt();
    let end = duration * unit;
    eprintln!("{counts:?} voxels of {:.2} mm", 1e3 * h);
    println!("time,dt,retries,inflow,outflow,dam_x,dam_z,floor_z,friction_x");
    let still = RigidWallVelocity::STATIONARY;
    let start = Instant::now();
    let longest = 0.05 * unit;
    let mut request = 0.1 * longest;
    let mut steps = 0;
    // Time, flow in, flow out and force on the dam in the second half.
    let mut sums = [0.; 5];
    let mut crest = vec![0.; n];
    while end - tank.state().time() > 1e-9 * end {
        let limit = request.min(end - tank.state().time());
        let r = tank.step_up_to(limit, |_| still, |_| false)?;
        request = r.next_dt(longest);
        steps += 1;
        let water = |side: usize| {
            let exchange = r.transport.open_exchange[0][side];
            (exchange.volume_in_m3[0] - exchange.volume_out_m3[0]) / (r.dt * width)
        };
        let load = tank.body_loads()[0];
        let force = load.total().force_n.map(|f| f / width);
        println!(
            "{:.4},{:.3e},{},{:.5},{:.5},{:.2},{:.2},{:.2},{:.3}",
            r.time / unit,
            r.dt,
            r.retries,
            water(0),
            -water(1),
            force[0],
            force[2],
            tank.wall_loads()[2][0].total().force_n[2] / width,
            load.viscosity.force_n[0] / width,
        );
        if r.time > 0.5 * end {
            for (sum, value) in sums
                .iter_mut()
                .zip([1., water(0), -water(1), force[0], force[2]])
            {
                *sum += r.dt * value;
            }
            for (i, sum) in crest.iter_mut().enumerate() {
                *sum += r.dt * pressure_above(&tank, &grid, (i as f64 + 0.5) / n as f64);
            }
        }
    }
    let elapsed = start.elapsed().as_secs_f64();
    eprintln!(
        "{steps} steps in {elapsed:.1} s, {:.2} million cell steps/s",
        steps as f64 * grid.cell_len() as f64 / elapsed / 1e6
    );
    let [inflow, outflow, dam_x, dam_z] = [1, 2, 3, 4].map(|k| sums[k] / sums[0]);
    let head = level * DESIGN;
    let depth = head + DAM * DESIGN;
    let scale = (2. * GRAVITY * head.powi(3)).sqrt();
    let expected = theory(head / DESIGN);
    eprintln!(
        "flow in {inflow:.5} and out {outflow:.5} m2/s, coefficient {:.4} in and {:.4} out, theory {expected:.4} ({:.3})",
        inflow / scale,
        outflow / scale,
        outflow / scale / expected
    );
    let still = 0.5 * DENSITY * GRAVITY * (depth.powi(2) - head.powi(2));
    eprintln!(
        "force on the dam {dam_x:.1} N/m along the stream ({:.3} of still water up to the \
         crest), {dam_z:.1} N/m up",
        dam_x / still
    );
    let heads = crest
        .iter()
        .map(|p| format!("{:.3}", p / sums[0] / (DENSITY * GRAVITY * DESIGN)))
        .collect::<Vec<_>>();
    eprintln!(
        "pressure behind the crest in design heads: {}",
        heads.join(" ")
    );
    Ok(())
}

/// Pressure on the dam at `x` design heads behind the crest, from the first two
/// full voxels above it.
fn pressure_above(tank: &MovingCutTank, grid: &GridGeometry, x: f64) -> f64 {
    let state = tank.state();
    let (Some(pressure), Some(cut)) = (state.pressure(), state.cut_cell_geometry()) else {
        return 0.;
    };
    let [nx, ny, nz] = grid.counts();
    let h = grid.spacing()[0];
    let i = ((x * DESIGN - grid.origin()[0]) / h) as usize;
    let column = |k: usize| i + nx * (ny / 2 + ny * k);
    let full = (1. - 1e-9) * grid.cell_volume();
    let Some(k) = (0..nz - 1).find(|&k| cut.fluid_volumes()[column(k)] > full) else {
        return 0.;
    };
    let height = (k as f64 + 0.5) + (grid.origin()[2] - surface(x) * DESIGN) / h;
    let [near, far] = [k, k + 1].map(|k| pressure[column(k)]);
    near + height * (near - far)
}
