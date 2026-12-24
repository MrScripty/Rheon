//! A wedge that hits still water at a constant speed, without gravity. The
//! flow keeps its shape while it grows, so the force rises linearly in time.
//! Run with `cargo run --release --features parallel --example voxel_wedge_entry -- 256 30`.
use rheon::{
    CollisionMesh, GridGeometry, MeshPolicy, PressureSettings,
    voxel_material::{
        CrossingBodies, MaterialPair, MovingCutTank, PressureBackend, RigidWallVelocity,
        VoxelMaterialConfig, VoxelMaterialPhysics,
    },
};
use std::{error::Error, f64::consts::FRAC_2_PI, time::Instant};

/// The low end of x is the plane of symmetry. Its wall has no friction.
const WIDTH: f64 = 1.;
const HEIGHT: f64 = 1.5;
const WATER: f64 = 1.;
const LAYERS: u32 = 4;
const SPEED: f64 = 4.;
/// Half of the wedge at its top, off the planes of the grid, and the part
/// that gets wet.
const CHINE: f64 = 0.2537;
const WET: f64 = 0.2;
const PARTS: usize = 8;

/// Vertical force on the whole wedge over ρV³t per metre, from the
/// similarity solution of Zhao and Faltinsen (1993).
const REFERENCE: [(f64, f64); 5] = [
    (15., 85.522),
    (20., 42.485),
    (25., 23.657),
    (30., 14.139),
    (40., 5.477),
];

fn wedge(keel: f64, slope: f64, depth: f64) -> Result<CollisionMesh, Box<dyn Error>> {
    let top = keel + CHINE * slope;
    let section = [[0., keel], [CHINE, top], [-CHINE, top]];
    // It reaches through both end walls and the plane of symmetry.
    let vertices = [-depth, 2. * depth]
        .iter()
        .flat_map(|&z| section.map(|[x, y]| [x, y, z]))
        .collect();
    let mut faces = vec![[0, 2, 1], [3, 4, 5]];
    for (a, b) in [(0, 1), (1, 2), (2, 0)] {
        faces.extend([[a, b, b + 3], [a, b + 3, a + 3]]);
    }
    Ok(CollisionMesh::new(
        vertices,
        faces,
        MeshPolicy::TwoSidedSurface,
    )?)
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let (args, backend) = match args.as_slice() {
        [args @ .., last] if last == "cuda" => (args, PressureBackend::CudaMultigrid),
        args => (args, PressureBackend::Multigrid),
    };
    let [cells, deadrise] = args else {
        return Err("expected cells per metre, deadrise in degrees and [cuda]".into());
    };
    let n = cells.parse::<u32>()?;
    let deadrise = deadrise.parse::<f64>()?;
    let reference = REFERENCE.iter().find(|r| r.0 == deadrise);
    let Some(&(_, reference)) = reference else {
        return Err("choose a deadrise of 15, 20, 25, 30 or 40 degrees".into());
    };
    if !((64..=640).contains(&n) && n.is_multiple_of(32)) {
        return Err("choose a multiple of 32 from 64 to 640 cells/m".into());
    }
    let h = 1. / f64::from(n);
    let depth = f64::from(LAYERS) * h;
    let counts = [WIDTH, HEIGHT, depth].map(|length| (length * f64::from(n)).round() as u64);
    let grid = GridGeometry::new(counts, [h; 3], [0.; 3])?;
    let row = grid.counts()[0];
    let initial = (0..grid.cell_len())
        .map(|i| {
            let y = ((i / row % grid.counts()[1]) as f64 + 0.5) * h;
            f64::from(u8::from(y < WATER))
        })
        .collect::<Vec<_>>();
    let slope = deadrise.to_radians().tan();
    // Off the planes of the grid.
    let gap = 0.37 * h;
    let mesh = wedge(WATER + gap, slope, depth)?;
    let mut tank = MovingCutTank::new_with_crossing_bodies(
        grid.clone(),
        MaterialPair::water_air(),
        &initial,
        VoxelMaterialConfig {
            gravity: [0.; 3],
            pressure: PressureSettings {
                relative_residual: 1e-9,
                absolute_residual: 1e-12,
                divergence_limit: 1e-5,
                max_iterations: 2000,
            },
            memory_limit: 12 << 30,
        },
        VoxelMaterialPhysics::default(),
        backend,
        CrossingBodies {
            meshes: &[&mesh],
            crossed: [[true, false], [false; 2], [true; 2]],
        },
    )?;
    let motion = RigidWallVelocity {
        translation_m_s: [0., -SPEED, 0.],
        ..RigidWallVelocity::STATIONARY
    };
    // The water rises along the wedge to π/2 times the wetted width of
    // still water.
    let end = WET * FRAC_2_PI * slope / SPEED;
    let contact = gap / SPEED;
    // Per metre of the whole wedge. Water at 1000 kg/m³.
    let unit = 1000. * SPEED.powi(3) * depth / 2.;
    println!("s,dt,retries,courant,force,pressure_force,water_error_m3,iterations");
    let start = Instant::now();
    let mut steps = 0;
    let mut courant_speed = SPEED;
    let mut impulse = [0.; PARTS];
    while contact + end - tank.state().time() > 1e-9 * end {
        let t = tank.state().time();
        // Stop at the end of each part.
        let part = ((t - contact).max(0.) / end * PARTS as f64 + 1e-6) as usize;
        let next = contact + end * (part + 1) as f64 / PARTS as f64;
        let limit = (0.4 * h / courant_speed).min(next - t);
        let r = tank.step_up_to(limit, |_| motion, |_| false)?;
        courant_speed = (r.endpoint_courant * h / r.dt).max(SPEED);
        steps += 1;
        let load = tank.body_loads()[0];
        let force = load.total().force_n[1] / unit;
        impulse[part.min(PARTS - 1)] += force * r.dt;
        let since = (r.time - contact).max(0.1 * end / PARTS as f64);
        println!(
            "{:.7},{:.3e},{},{:.3},{:.4},{:.4},{:.2e},{}",
            r.time,
            r.dt,
            r.retries,
            r.endpoint_courant,
            force / since,
            load.pressure.force_n[1] / unit / since,
            r.cumulative_phase_errors_m3[0],
            r.projection.pressure.iterations
        );
    }
    let elapsed = start.elapsed().as_secs_f64();
    eprintln!(
        "{steps} steps in {elapsed:.1} s, {:.2} million cell steps/s",
        steps as f64 * grid.cell_len() as f64 / elapsed / 1e6
    );
    eprintln!("wetted cells, F/(rho V^3 t), over the reference {reference}");
    for (i, sum) in impulse.iter().enumerate() {
        let [a, b] = [i, i + 1].map(|i| end * i as f64 / PARTS as f64);
        let mean = sum / (0.5 * (b * b - a * a));
        let wet = 0.5 * (a + b) / end * WET / h;
        eprintln!("{wet:.1} {mean:.3} {:.3}", mean / reference);
    }
    Ok(())
}
