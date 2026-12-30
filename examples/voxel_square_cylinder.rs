//! Turbulent flow past a square cylinder at a Reynolds number of 21,400.
//! Run with `cargo run --release --features parallel --example voxel_square_cylinder -- 8 80 eddies`.
use rheon::{
    Axis, CollisionMesh, GridGeometry, MeshPolicy, PressureSettings,
    voxel_material::{
        CrossingBodies, Inflow, MaterialPair, MaterialProperties, MomentumTransport, MovingCutTank,
        OpenFace, PressureBackend, RigidWallVelocity, VoxelMaterialConfig, VoxelMaterialPhysics,
    },
};
use std::{error::Error, time::Instant};

const REYNOLDS: f64 = 21_400.;
/// Length, height and width of the stream in sides of the cylinder.
const DOMAIN: [f64; 3] = [20., 14., 4.];
const CENTER: [f64; 2] = [5., 7.];
/// The wake settles during this time.
const SETTLE: f64 = 20.;

fn cylinder() -> Result<CollisionMesh, Box<dyn Error>> {
    let mut vertices = Vec::new();
    for z in [-1., DOMAIN[2] + 1.] {
        for [x, y] in [[-0.5, -0.5], [0.5, -0.5], [0.5, 0.5], [-0.5, 0.5]] {
            vertices.push([CENTER[0] + x, CENTER[1] + y, z]);
        }
    }
    let mut faces = vec![[0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7]];
    for a in 0..4 {
        let b = (a + 1) % 4;
        faces.extend([[a, b, b + 4], [a, b + 4, a + 4]]);
    }
    Ok(CollisionMesh::new(
        vertices,
        faces,
        MeshPolicy::ConvexSolid,
    )?)
}

/// Repeatable numbers from -1 to 1 without any order.
fn noise(axis: Axis, p: [usize; 3]) -> f64 {
    let mut x = p.iter().fold(axis as u64 + 1, |x, &p| {
        (x ^ p as u64)
            .wrapping_mul(0x9e37_79b9_7f4a_7c15)
            .rotate_left(29)
    });
    x = (x ^ (x >> 32)).wrapping_mul(0xd6e8_feb8_6659_fd93);
    (x >> 11) as f64 / (1_u64 << 52) as f64 - 1.
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let (args, backend) = match args.as_slice() {
        [args @ .., last] if last == "cuda" => (args, PressureBackend::CudaMultigrid),
        args => (args, PressureBackend::Multigrid),
    };
    let [cells, seconds, model] = args else {
        return Err("expected cells per side, seconds, eddies or plain, and [cuda]".into());
    };
    let n = cells.parse::<u32>()?;
    let end = seconds.parse::<f64>()?;
    if !(4..=32).contains(&n) || !n.is_multiple_of(2) || !(1. ..=1000.).contains(&end) {
        return Err("choose 4 to 32 cells per side, an even number, and 1 to 1000 s".into());
    }
    let eddies = match model.as_str() {
        "eddies" => true,
        "plain" => false,
        _ => return Err("choose eddies or plain".into()),
    };
    // Side, speed and density are 1.
    let h = 1. / f64::from(n);
    let counts = DOMAIN.map(|length| (length * f64::from(n)).round() as u64);
    let grid = GridGeometry::new(counts, [h; 3], [0.; 3])?;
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
    let mesh = cylinder()?;
    let mut tank = MovingCutTank::new_with_crossing_bodies(
        grid.clone(),
        MaterialPair::new(fluid, fluid),
        &vec![1.; grid.cell_len()],
        VoxelMaterialConfig {
            gravity: [0.; 3],
            pressure: PressureSettings::for_flow(1., h),
            memory_limit: 24 << 30,
        },
        physics,
        backend,
        CrossingBodies {
            meshes: &[&mesh],
            crossed: [[false; 2], [false; 2], [true; 2]],
        },
    )?;
    tank.set_momentum_transport(MomentumTransport::LimitedLinear)?;
    if eddies {
        tank.enable_large_eddies(0.5)?;
    }
    // Small disorder starts the vortices and the eddies along the cylinder.
    tank.initialize_velocity(RigidWallVelocity::STATIONARY, |axis, p| {
        let stream = if axis == Axis::X { 1. } else { 0. };
        stream + 0.1 * noise(axis, p)
    })?;
    println!("s,dt,drag,lift,side,iterations");
    let start = Instant::now();
    let mut request = 0.2 * h;
    let mut samples = Vec::new();
    let mut steps = 0;
    while end - tank.state().time() > 1e-9 * end {
        let left = end - tank.state().time();
        let rest = |_: f64| RigidWallVelocity::STATIONARY;
        let r = tank.step_up_to(request.min(left), rest, |_| false)?;
        request = r.next_dt(0.5 * h);
        steps += 1;
        let load = tank.body_loads()[0];
        let [drag, lift, side] = load.total().force_n.map(|f| f / (0.5 * DOMAIN[2]));
        samples.push([r.time, r.dt, drag, lift]);
        println!(
            "{:.5},{:.3e},{drag:.4},{lift:.4},{side:.4},{}",
            r.time, r.dt, r.projection.pressure.iterations
        );
    }
    let elapsed = start.elapsed().as_secs_f64();
    eprintln!(
        "{steps} steps in {elapsed:.1} s, {:.2} million cell steps/s",
        steps as f64 * grid.cell_len() as f64 / elapsed / 1e6
    );
    samples.retain(|s| s[0] > SETTLE);
    let time = samples.iter().map(|s| s[1]).sum::<f64>();
    if time == 0. {
        return Err("the wake needs more than 20 s to settle".into());
    }
    let mean = |value: &dyn Fn(&[f64; 4]) -> f64| {
        samples.iter().map(|s| s[1] * value(s)).sum::<f64>() / time
    };
    let [drag, lift] = [2, 3].map(|k| mean(&|s| s[k]));
    let [drag_rms, lift_rms] =
        [(2, drag), (3, lift)].map(|(k, m)| mean(&|s| (s[k] - m).powi(2)).sqrt());
    // A new period starts when the lift rises through its mean after it was
    // clearly below.
    let mut low = false;
    let mut starts = Vec::new();
    for s in &samples {
        let swing = s[3] - lift;
        low |= swing < -0.5 * lift_rms;
        if low && swing > 0. {
            low = false;
            starts.push(s[0]);
        }
    }
    let strouhal = match starts.as_slice() {
        [first, .., last] => (starts.len() - 1) as f64 / (last - first),
        _ => f64::NAN,
    };
    eprintln!(
        "{} periods: drag {drag:.3} rms {drag_rms:.3}, lift {lift:.3} rms {lift_rms:.3}, \
         Strouhal number {strouhal:.4}",
        starts.len().saturating_sub(1)
    );
    if let Some(eddies) = tank.eddy_viscosity() {
        eprintln!("eddy viscosity {eddies:?}");
    }
    Ok(())
}
