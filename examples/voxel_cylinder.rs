//! Vortices behind a round cylinder at a Reynolds number of 100.
//! Run with `cargo run --release --features parallel --example voxel_cylinder -- 12 limited 100 48 1.1`.
use rheon::{
    CollisionMesh, MeshPolicy, PressureSettings,
    voxel_material::{
        CrossingBodies, Inflow, MaterialPair, MaterialProperties, MomentumTransport, MovingCutTank,
        OpenFace, PressureBackend, RigidWallVelocity, StretchedGrid, VoxelMaterialConfig,
        VoxelMaterialPhysics,
    },
};
use std::{error::Error, f64::consts::TAU, time::Instant};

const LAYERS: u32 = 4;
const REYNOLDS: f64 = 100.;
/// The cylinder turns back and forth once to start the vortices.
const KICK: f64 = 4.;
/// Equal voxels around the cylinder, relative to its centre, if others grow.
const CORE: [[f64; 2]; 2] = [[-1.5, 6.5], [-2., 2.]];

fn cylinder(sides: usize, center: [f64; 2], depth: f64) -> Result<CollisionMesh, Box<dyn Error>> {
    // The polygon has the area of the circle.
    let step = TAU / sides as f64;
    let radius = 0.5 * (step / step.sin()).sqrt();
    let mut vertices = vec![
        [center[0], center[1], -depth],
        [center[0], center[1], 2. * depth],
    ];
    for s in 0..sides {
        let (sin, cos) = (step * (s as f64 + 0.3)).sin_cos();
        let [x, y] = [center[0] + radius * cos, center[1] + radius * sin];
        vertices.extend([[x, y, -depth], [x, y, 2. * depth]]);
    }
    let mut faces = Vec::new();
    for s in 0..sides {
        let [a, b] = [2 + 2 * s, 2 + 2 * ((s + 1) % sides)];
        faces.extend([
            [0, b, a],
            [1, a + 1, b + 1],
            [a, b, b + 1],
            [a, b + 1, a + 1],
        ]);
    }
    let policy = MeshPolicy::TwoSidedSurface;
    Ok(CollisionMesh::new(vertices, faces, policy)?)
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let (args, backend) = match args.as_slice() {
        [args @ .., last] if last == "cuda" => (args, PressureBackend::CudaMultigrid),
        args => (args, PressureBackend::Multigrid),
    };
    let (args, width, growth) = match args {
        [a, b, c] => ([a, b, c], 12, None),
        [a, b, c, width] => ([a, b, c], width.parse::<u32>()?, None),
        [a, b, c, width, growth] => (
            [a, b, c],
            width.parse::<u32>()?,
            Some(growth.parse::<f64>()?),
        ),
        _ => {
            return Err(
                "expected cells per diameter, donor or limited, seconds, [diameters across the \
                 stream, [growth of the voxels]] and [cuda]"
                    .into(),
            );
        }
    };
    let [cells, method, seconds] = args;
    let n = cells.parse::<u32>()?;
    let end = seconds.parse::<f64>()?;
    let method = match method.as_str() {
        "donor" => MomentumTransport::DonorCell,
        "limited" => MomentumTransport::LimitedLinear,
        _ => return Err("choose donor or limited".into()),
    };
    if !(6..=48).contains(&n) || !(10. ..=1000.).contains(&end) {
        return Err("choose 6 to 48 cells per diameter and 10 to 1000 s".into());
    }
    if !(6..=96).contains(&width) || !width.is_multiple_of(6) {
        return Err("choose a stream of 6 to 96 diameters, a multiple of 6".into());
    }
    // Diameter, speed and density are 1. The cylinder keeps its place relative
    // to the stream.
    let width = f64::from(width);
    let length = width * 4. / 3.;
    let center = [width * 5. / 12., 0.5 * width];
    let h = 1. / f64::from(n);
    let depth = f64::from(LAYERS) * h;
    let domain = [[0., length], [0., width], [0., depth]];
    let grid = match growth {
        None => StretchedGrid::new(h, domain, domain, 1.1)?,
        Some(growth) => {
            let [x, y] = [0, 1].map(|d| CORE[d].map(|side| center[d] + side));
            StretchedGrid::new(h, [x, y, domain[2]], domain, growth)?
        }
    };
    let mesh = cylinder(96, center, depth)?;
    let inflow = Inflow {
        liquid_fraction: 1.,
        temperature_kelvin: 293.15,
    };
    let mut physics = VoxelMaterialPhysics::default();
    physics.open_boundaries.0[0] = [
        Some(OpenFace::VelocityInlet {
            speed_m_s: 1.,
            inflow,
        }),
        Some(OpenFace::Pressure {
            pressure_pa: 0.,
            inflow,
        }),
    ];
    let fluid = MaterialProperties::new(1., 1. / REYNOLDS)?;
    let mut tank = MovingCutTank::new_stretched(
        &grid,
        MaterialPair::new(fluid, fluid),
        &vec![1.; grid.cell_len()],
        VoxelMaterialConfig {
            gravity: [0.; 3],
            pressure: PressureSettings::for_flow(1., h),
            memory_limit: 12 << 30,
        },
        physics,
        backend,
        CrossingBodies {
            meshes: &[&mesh],
            crossed: [[false; 2], [false; 2], [true; 2]],
        },
    )?;
    tank.set_momentum_transport(method)?;
    println!("s,dt,retries,courant,drag,lift,friction_drag,iterations");
    let start = Instant::now();
    let longest = 0.5 * h;
    let mut request = 0.2 * h;
    let mut samples = Vec::new();
    let mut steps = 0;
    while end - tank.state().time() > 1e-9 * end {
        let t = tank.state().time();
        let motion = |dt: f64| {
            let phase = (t + 0.5 * dt) / KICK;
            let spin = if phase < 1. { (TAU * phase).sin() } else { 0. };
            RigidWallVelocity {
                translation_m_s: [0.; 3],
                angular_velocity_rad_s: [0., 0., spin],
                pivot_m: [center[0], center[1], 0.],
            }
        };
        let r = tank.step_up_to(request.min(end - t), motion, |_| false)?;
        request = r.next_dt(longest);
        steps += 1;
        let load = tank.body_loads()[0];
        let unit = 0.5 * depth;
        let [drag, lift, _] = load.total().force_n.map(|f| f / unit);
        samples.push([r.time, r.dt, drag, lift]);
        println!(
            "{:.5},{:.3e},{},{:.3},{drag:.4},{lift:.4},{:.4},{}",
            r.time,
            r.dt,
            r.retries,
            r.endpoint_courant,
            load.viscosity.force_n[0] / unit,
            r.projection.pressure.iterations
        );
    }
    let elapsed = start.elapsed().as_secs_f64();
    eprintln!(
        "{steps} steps in {elapsed:.1} s, {:.2} million cell steps/s",
        steps as f64 * grid.cell_len() as f64 / elapsed / 1e6
    );
    // Whole periods in the last half of the run.
    let half = samples.iter().filter(|s| s[0] > 0.5 * end).copied();
    let half = half.collect::<Vec<_>>();
    let mean = |k: usize, s: &[[f64; 4]]| {
        let time = s.iter().map(|s| s[1]).sum::<f64>();
        s.iter().map(|s| s[1] * s[k]).sum::<f64>() / time
    };
    let offset = mean(3, &half);
    let crossings = half
        .windows(2)
        .filter(|w| w[0][3] < offset && w[1][3] >= offset)
        .map(|w| w[1][0])
        .collect::<Vec<_>>();
    let (Some(first), Some(last)) = (crossings.first(), crossings.last()) else {
        return Err("no vortices in the last half of the run".into());
    };
    let whole = half.iter().filter(|s| s[0] > *first && s[0] <= *last);
    let whole = whole.copied().collect::<Vec<_>>();
    let drag = mean(2, &whole);
    let lift = mean(3, &whole);
    let square = whole
        .iter()
        .map(|s| [s[0], s[1], s[2], (s[3] - lift).powi(2)]);
    let rms = mean(3, &square.collect::<Vec<_>>()).sqrt();
    let periods = crossings.len() - 1;
    eprintln!(
        "{periods} periods: drag {drag:.4}, lift mean {lift:.4} rms {rms:.4}, Strouhal number {:.4}",
        periods as f64 / (last - first)
    );
    Ok(())
}
