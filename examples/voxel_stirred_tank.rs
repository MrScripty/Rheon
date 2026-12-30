//! A paddle with four flat blades stirs a closed cubic tank. The dimensions
//! and fluids follow a measured series of power numbers.
//! Run with `cargo run --release --features parallel --example voxel_stirred_tank -- 48 A-5 oil 247 5`.
use rheon::{
    Axis, CollisionMesh, GridGeometry, MeshPolicy, PressureSettings,
    voxel_material::{
        MaterialPair, MaterialProperties, MomentumTransport, MovingCutTank, NoSlipWalls,
        PressureBackend, RigidWallVelocity, VoxelMaterialConfig, VoxelMaterialPhysics,
        VoxelMaterialState,
    },
};
use std::{
    error::Error,
    f64::consts::{FRAC_PI_2, TAU},
    time::Instant,
};

const INCH: f64 = 0.0254;
/// Inner width, depth and height of the tank.
const TANK: f64 = 10. * INCH;
/// Name, tip diameter and blade height in inches.
const PADDLES: [(&str, f64, f64); 4] = [
    ("A-2", 4.98, 0.98),
    ("A-3", 7.47, 0.97),
    ("A-4", 6.73, 1.64),
    ("A-5", 4.99, 1.98),
];
/// Name, density in kg/m³ and dynamic viscosity in Pa s at 20 °C.
const FLUIDS: [(&str, f64, f64); 3] = [
    ("oil", 864.0, 0.19406),
    ("glycerin", 1177.8, 0.020596),
    ("water", 998.3, 0.0010020),
];
/// Radius of the hub, relative to the tip diameter. Read off a drawing.
const HUB: f64 = 0.088;

/// Four upright blades on a round hub at half the height of the tank.
fn paddle(
    diameter: f64,
    height: f64,
    thickness: f64,
    angle: f64,
) -> Result<CollisionMesh, Box<dyn Error>> {
    const ARC: usize = 3;
    let (tip, hub, half) = (0.5 * diameter, HUB * diameter, 0.5 * thickness);
    let root = (hub * hub - half * half).sqrt();
    let start = (half / hub).asin();
    let mut outline = Vec::new();
    for blade in 0..4 {
        let turn = angle + FRAC_PI_2 * f64::from(blade);
        let (sin, cos) = turn.sin_cos();
        for [r, w] in [[root, -half], [tip, -half], [tip, half], [root, half]] {
            outline.push([r * cos - w * sin, r * sin + w * cos]);
        }
        for i in 1..=ARC {
            let along = start + (FRAC_PI_2 - 2. * start) * i as f64 / (ARC + 1) as f64;
            let (sin, cos) = (turn + along).sin_cos();
            outline.push([hub * cos, hub * sin]);
        }
    }
    let n = outline.len();
    let middle = 0.5 * TANK;
    let levels = [middle - 0.5 * height, middle + 0.5 * height];
    let mut vertices = Vec::new();
    for y in levels {
        vertices.extend(outline.iter().map(|&[x, z]| [middle + x, y, middle + z]));
    }
    vertices.extend(levels.map(|y| [middle, y, middle]));
    let mut faces = Vec::new();
    for a in 0..n {
        let b = (a + 1) % n;
        faces.extend([[2 * n, a, b], [2 * n + 1, n + b, n + a]]);
        faces.extend([[a, n + a, b], [b, n + a, n + b]]);
    }
    Ok(CollisionMesh::new(
        vertices,
        faces,
        MeshPolicy::TwoSidedSurface,
    )?)
}

/// Kinetic energy, and angular momentum about the shaft.
fn measure(state: &VoxelMaterialState, density: f64) -> [f64; 2] {
    let grid = state.geometry();
    let [nx, ny, _] = grid.counts();
    let h = grid.spacing();
    let volumes = state.cut_cell_geometry().map(|cut| cut.fluid_volumes());
    let [u, v, w] = [Axis::X, Axis::Y, Axis::Z].map(|axis| state.velocity(axis));
    let mut total = [0.; 2];
    for id in 0..grid.cell_len() {
        let mass = density * volumes.map_or(0., |v| v[id]);
        let [i, j, k] = [id % nx, id / nx % ny, id / (nx * ny)];
        let x = (i as f64 + 0.5) * h[0] - 0.5 * TANK;
        let z = (k as f64 + 0.5) * h[2] - 0.5 * TANK;
        let a = i + (nx + 1) * (j + ny * k);
        let b = i + nx * (j + (ny + 1) * k);
        let speed = [
            0.5 * (u[a] + u[a + 1]),
            0.5 * (v[b] + v[b + nx]),
            0.5 * (w[id] + w[id + nx * ny]),
        ];
        total[0] += 0.5 * mass * speed.iter().map(|s| s * s).sum::<f64>();
        total[1] += mass * (z * speed[0] - x * speed[2]);
    }
    total
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let (args, device) = match args.as_slice() {
        [args @ .., last] if last == "cuda" => (args, true),
        args => (args, false),
    };
    // Turbulent flow needs a sharp transport of momentum too.
    let (args, transport, eddies) = match args {
        [args @ .., last] if last == "eddies" => (args, MomentumTransport::LimitedLinear, true),
        [args @ .., last] if last == "limited" => (args, MomentumTransport::LimitedLinear, false),
        args => (args, MomentumTransport::DonorCell, false),
    };
    let (args, thickness) = match args {
        [args @ .., last] if args.len() == 5 => (args, last.parse::<f64>()?),
        args => (args, 0.125),
    };
    let [cells, name, fluid, rpm, turns] = args else {
        return Err(
            "expected cells, paddle, fluid, turns per minute, turns, [blade thickness in inches], [limited or eddies] and [cuda]".into(),
        );
    };
    let n = cells.parse::<u32>()?;
    let (rpm, turns) = (rpm.parse::<f64>()?, turns.parse::<f64>()?);
    let &(_, diameter, height) = PADDLES
        .iter()
        .find(|p| p.0 == name)
        .ok_or("choose paddle A-2, A-3, A-4 or A-5")?;
    let &(_, density, viscosity) = FLUIDS
        .iter()
        .find(|f| f.0 == fluid)
        .ok_or("choose oil, glycerin or water")?;
    let valid = (24..=256).contains(&n)
        && rpm > 0.
        && rpm <= 1000.
        && turns > 0.
        && turns <= 200.
        && (0.02..=0.5).contains(&thickness);
    if !valid {
        return Err("choose 24 to 256 cells, up to 1000 rpm, up to 200 turns and a thickness of 0.02 to 0.5 inches".into());
    }
    let (diameter, height) = (diameter * INCH, height * INCH);
    let speed = rpm / 60.;
    let omega = TAU * speed;
    let h = TANK / f64::from(n);
    let grid = GridGeometry::new([u64::from(n); 3], [h; 3], [0.; 3])?;
    let rotor = paddle(diameter, height, thickness * INCH, 0.13)?;
    let mut tank = MovingCutTank::new_with_fragmented_bodies(
        grid.clone(),
        MaterialPair::new(
            MaterialProperties::new(density, viscosity)?,
            MaterialPair::water_air().gas(),
        ),
        &vec![1.; grid.cell_len()],
        VoxelMaterialConfig {
            gravity: [0.; 3],
            pressure: PressureSettings::for_flow(0.5 * diameter * omega, h),
            memory_limit: 12 << 30,
        },
        VoxelMaterialPhysics {
            no_slip_walls: NoSlipWalls([[true; 2]; 3]),
            ..Default::default()
        },
        if device {
            PressureBackend::CudaMultigrid
        } else {
            PressureBackend::Multigrid
        },
        &[&rotor],
    )?;
    tank.set_momentum_transport(transport)?;
    if eddies {
        tank.enable_large_eddies(0.5)?;
    }
    if device {
        tank.enable_cuda_viscosity(16 << 30)?;
    }
    let motion = RigidWallVelocity {
        translation_m_s: [0.; 3],
        angular_velocity_rad_s: [0., omega, 0.],
        pivot_m: [0.5 * TANK; 3],
    };
    eprintln!(
        "Reynolds number {:.0}, {:.1} voxels per blade thickness",
        density * speed * diameter * diameter / viscosity,
        thickness * INCH / h
    );
    let scale = density * speed.powi(3) * diameter.powi(5);
    let end = turns / speed;
    println!(
        "turns,dt,retries,power_number,friction_part,kinetic_energy_j,angular_momentum_kg_m2_s,iterations"
    );
    let start = Instant::now();
    let mut steps = 0;
    // The solver accepts up to half a voxel. It often rejects a step that
    // moves a thin blade by almost its thickness.
    let travel = (0.35 * h).min(0.7 * thickness * INCH);
    let longest = 2. * travel / (diameter * omega);
    let mut request = longest;
    while end - tank.state().time() > 1e-9 {
        let t = tank.state().time();
        let limit = request.min(end - t);
        let r = tank.step_bodies_up_to(limit, |_, _| motion, |_| false)?;
        request = r.next_dt(longest);
        steps += 1;
        let load = tank.body_loads()[0];
        let [energy, swirl] = measure(tank.state(), density);
        println!(
            "{:.5},{:.3e},{},{:.4},{:.4},{:.5},{:.6},{}",
            r.time * speed,
            r.dt,
            r.retries,
            -load.power_w() / scale,
            -load.viscosity.torque_n_m[1] * omega / scale,
            energy,
            swirl,
            r.projection.pressure.iterations
        );
    }
    let elapsed = start.elapsed().as_secs_f64();
    eprintln!(
        "{steps} steps in {elapsed:.1} s, {:.2} million cell steps/s",
        steps as f64 * grid.cell_len() as f64 / elapsed / 1e6
    );
    Ok(())
}
