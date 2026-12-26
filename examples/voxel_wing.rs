//! Lift and drag of a NACA 0012 aerofoil at a Reynolds number of 500.
//! Run with `cargo run --release --features parallel --example voxel_wing -- 32 8 12`.
use rheon::{
    CollisionMesh, MeshPolicy, PressureSettings,
    voxel_material::{
        CrossingBodies, Inflow, MaterialPair, MaterialProperties, MomentumTransport, MovingCutTank,
        OpenFace, PressureBackend, RigidWallVelocity, StretchedGrid, VoxelMaterialConfig,
        VoxelMaterialPhysics,
    },
};
use std::{error::Error, f64::consts::PI, time::Instant};

/// In chords. Speed and density are 1.
const LENGTH: f64 = 7.;
const WIDTH: f64 = 6.;
const LAYERS: u32 = 4;
/// Position of the quarter chord, about which the wing is pitched.
const PIVOT: [f64; 2] = [2.5, 3.];
const REYNOLDS: f64 = 500.;

/// Equal voxels surround the wing in a wide stream.
const CORE: [[f64; 2]; 2] = [[2., 4.], [2.5, 3.5]];
/// Ratio between the widths of neighboring layers outside of the core.
const GROWTH: f64 = 1.1;

/// Half of the thickness at a distance from the nose, with a sharp tail.
fn half_thickness(x: f64) -> f64 {
    let series =
        0.2969 * x.sqrt() - 0.126 * x - 0.3516 * x * x + 0.2843 * x.powi(3) - 0.1036 * x.powi(4);
    0.6 * series
}

/// A straight wing that passes through both side walls, nose up.
fn wing(panels: usize, degrees: f64, depth: f64) -> Result<CollisionMesh, Box<dyn Error>> {
    // From the tail over the top to the nose and back below, with short
    // panels at both ends.
    let count = 2 * panels;
    let (sin, cos) = degrees.to_radians().sin_cos();
    let mut vertices = Vec::new();
    for s in 0..count {
        let x = 0.5 * (1. + (PI * s as f64 / panels as f64).cos());
        let y = match s {
            _ if s == 0 || s == panels => 0.,
            _ if s < panels => half_thickness(x),
            _ => -half_thickness(x),
        };
        let x = x - 0.25;
        let [x, y] = [PIVOT[0] + x * cos + y * sin, PIVOT[1] - x * sin + y * cos];
        vertices.extend([[x, y, -depth], [x, y, 2. * depth]]);
    }
    let at = |s: usize| 2 * (s % count);
    let mut faces = Vec::new();
    for s in 0..count {
        let [a, b] = [at(s), at(s + 1)];
        faces.extend([[a, b, b + 1], [a, b + 1, a + 1]]);
    }
    // Strips between the upper and lower points at the same distance.
    for s in 0..panels {
        let [a, b, c, d] = [at(s), at(s + 1), at(count - s - 1), at(count - s)];
        for [i, j, k] in [[a, b, c], [a, c, d]] {
            if i != j && j != k && k != i {
                faces.extend([[i, k, j], [i + 1, j + 1, k + 1]]);
            }
        }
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
    let (args, wide) = match args {
        [args @ .., width] if args.len() == 3 => (args, Some(width.parse::<f64>()?)),
        args => (args, None),
    };
    let [cells, degrees, seconds] = args else {
        return Err(
            "expected cells per chord, angle of attack, seconds, [chords] and [cuda]".into(),
        );
    };
    let n = cells.parse::<u32>()?;
    let degrees = degrees.parse::<f64>()?;
    let end = seconds.parse::<f64>()?;
    if !(16..=256).contains(&n)
        || n % 2 != 0
        || !wide.is_none_or(|w| (6. ..=200.).contains(&w))
        || !(-20. ..=20.).contains(&degrees)
        || !(1. ..=1000.).contains(&end)
    {
        return Err("choose an even 16 to 256 cells per chord, -20 to 20 degrees, 1 to 1000 s and 6 to 200 chords".into());
    }
    let h = 1. / f64::from(n);
    let depth = f64::from(LAYERS) * h;
    let across = [0., depth];
    let domain = match wide {
        None => [[0., LENGTH], [0., WIDTH], across],
        Some(w) => {
            let side = |at: f64| [at - 0.5 * w, at + 0.5 * w];
            [side(PIVOT[0]), side(PIVOT[1]), across]
        }
    };
    let core = match wide {
        None => domain,
        Some(_) => [CORE[0], CORE[1], across],
    };
    let grid = StretchedGrid::new(h, core, domain, GROWTH)?;
    let mesh = wing(48, degrees, depth)?;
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
    tank.set_momentum_transport(MomentumTransport::LimitedLinear)?;
    println!("s,dt,retries,courant,drag,lift,friction_drag,iterations");
    let start = Instant::now();
    let still = RigidWallVelocity {
        translation_m_s: [0.; 3],
        angular_velocity_rad_s: [0.; 3],
        pivot_m: [PIVOT[0], PIVOT[1], 0.],
    };
    let longest = 0.5 * h;
    let mut request = 0.2 * h;
    let mut samples = Vec::new();
    while end - tank.state().time() > 1e-9 * end {
        let limit = request.min(end - tank.state().time());
        let r = tank.step_up_to(limit, |_| still, |_| false)?;
        request = r.next_dt(longest);
        let load = tank.body_loads()[0];
        let unit = 0.5 * depth;
        let [drag, lift, _] = load.total().force_n.map(|f| f / unit);
        let friction = load.viscosity.force_n[0] / unit;
        samples.push([r.time, r.dt, drag, lift, friction]);
        println!(
            "{:.5},{:.3e},{},{:.3},{drag:.5},{lift:.5},{friction:.5},{}",
            r.time, r.dt, r.retries, r.endpoint_courant, r.projection.pressure.iterations
        );
    }
    let elapsed = start.elapsed().as_secs_f64();
    let steps = samples.len();
    eprintln!(
        "{steps} steps in {elapsed:.1} s, {:.2} million cell steps/s",
        steps as f64 * grid.cell_len() as f64 / elapsed / 1e6
    );
    // The change between two parts of the run shows whether it has settled.
    for [from, to] in [[0.6, 0.8], [0.8, 1.]] {
        let part = samples
            .iter()
            .filter(|s| s[0] > from * end && s[0] <= to * end);
        let sum = part.fold([0.; 4], |a, s| {
            [
                a[0] + s[1],
                a[1] + s[1] * s[2],
                a[2] + s[1] * s[3],
                a[3] + s[1] * s[4],
            ]
        });
        let [drag, lift, friction] = [1, 2, 3].map(|k| sum[k] / sum[0]);
        eprintln!(
            "{:.1} to {:.1} s: drag {drag:.4} (friction {friction:.4}), lift {lift:.4}",
            from * end,
            to * end
        );
    }
    Ok(())
}
