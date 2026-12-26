//! A piston that fills its duct and pushes water through a slit in a plate.
//! The force follows from the pressure that is lost behind the plate.
//! Run with `cargo run --release --features parallel --example voxel_piston -- 320 0.5 limited`.
use rheon::{
    Axis, CollisionMesh, GridGeometry, MeshPolicy, PressureSettings,
    voxel_material::{
        CrossingBodies, Inflow, MaterialPair, MomentumTransport, MovingCutTank, OpenFace,
        PressureBackend, RigidWallVelocity, VoxelMaterialConfig, VoxelMaterialPhysics,
    },
};
use std::{error::Error, time::Instant};

const LENGTH: f64 = 1.;
/// Half of the duct. The low end of y is the plane of symmetry. No wall has
/// friction.
const HEIGHT: f64 = 0.05;
const LAYERS: u32 = 4;
/// Faces of the piston at the start, off the planes of the grid.
const PISTON: [f64; 2] = [0.0207, 0.0451];
const PLATE: [f64; 2] = [0.4993, 0.5013];
const SPEED: f64 = 0.1;
/// The piston reaches its speed during the first part of the stroke.
const RAMP: f64 = 0.5;
const END: f64 = 4.;
/// Longest step.
const LONGEST: f64 = 0.01;
/// The mean load of the last part counts.
const MEAN: f64 = 1.;

/// Opening of the slit over the height of the duct and the width of its jet
/// over the opening, from the theory of von Mises for a thin plate.
const CONTRACTION: [(f64, f64); 4] = [(0.4, 0.631), (0.5, 0.644), (0.6, 0.662), (0.7, 0.687)];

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
    let [cells, opening, method] = args else {
        return Err(
            "expected cells per metre, open part of the plate, donor or limited, and [cuda]".into(),
        );
    };
    let method = match method.as_str() {
        "donor" => MomentumTransport::DonorCell,
        "limited" => MomentumTransport::LimitedLinear,
        _ => return Err("choose donor or limited".into()),
    };
    let n = cells.parse::<u32>()?;
    let opening = opening.parse::<f64>()?;
    let Some(&(_, jet)) = CONTRACTION.iter().find(|c| c.0 == opening) else {
        return Err("choose an open part of 0.4, 0.5, 0.6 or 0.7".into());
    };
    if !((160..=960).contains(&n) && n.is_multiple_of(160)) {
        return Err("choose a multiple of 160 from 160 to 960 cells/m".into());
    }
    let h = 1. / f64::from(n);
    let depth = f64::from(LAYERS) * h;
    let counts = [LENGTH, HEIGHT, depth].map(|length| (length * f64::from(n)).round() as u64);
    let grid = GridGeometry::new(counts, [h; 3], [0.; 3])?;
    // Both reach through the walls. The piston seals the duct.
    let out = HEIGHT + depth;
    let piston = block([PISTON[0], -depth, -depth], [PISTON[1], out, 2. * depth])?;
    let plate = block(
        [PLATE[0], opening * HEIGHT, -depth],
        [PLATE[1], out, 2. * depth],
    )?;
    let water = MaterialPair::water_air();
    let mut physics = VoxelMaterialPhysics::default();
    // Each side of the piston has its own opening.
    physics.open_boundaries.0[0] = [Some(OpenFace::Pressure {
        pressure_pa: 0.,
        inflow: Inflow {
            liquid_fraction: 1.,
            temperature_kelvin: 293.15,
        },
    }); 2];
    let mut tank = MovingCutTank::new_with_crossing_bodies(
        grid.clone(),
        water,
        &vec![1.; grid.cell_len()],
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
        physics,
        backend,
        CrossingBodies {
            meshes: &[&piston, &plate],
            crossed: [[false; 2], [true; 2], [true; 2]],
        },
    )?;
    tank.set_momentum_transport(method)?;
    let speed = |t: f64| SPEED * (t / RAMP).min(1.);
    // The jet mixes with the water around it. All of its extra speed over
    // that of the duct is lost.
    let loss = (1. / (opening * jet) - 1.).powi(2);
    let area = HEIGHT * depth;
    let unit = 0.5 * water.liquid().density() * SPEED * SPEED * area;
    println!("s,dt,retries,courant,piston,plate,outflow_error,iterations");
    let start = Instant::now();
    let mut steps = 0;
    let mut request = LONGEST;
    let mut impulse = [0.; 2];
    let mut time = 0.;
    while END - tank.state().time() > 1e-9 {
        let t = tank.state().time();
        let limit = request.min(END - t);
        let motion = |body: usize, dt: f64| RigidWallVelocity {
            translation_m_s: [if body == 0 { speed(t + dt) } else { 0. }, 0., 0.],
            ..RigidWallVelocity::STATIONARY
        };
        let r = tank.step_bodies_up_to(limit, motion, |_| false)?;
        request = r.next_dt(LONGEST);
        steps += 1;
        // Water resists the piston and pushes the plate downstream.
        let loads = tank.body_loads();
        let force = [-loads[0].total().force_n[0], loads[1].total().force_n[0]];
        if r.time > END - MEAN {
            let dt = r.dt.min(r.time - (END - MEAN));
            impulse[0] += force[0] * dt;
            impulse[1] += force[1] * dt;
            time += dt;
        }
        let row = grid.counts()[0] + 1;
        let outflow = tank.state().velocity(Axis::X).chunks(row);
        let outflow = outflow.map(|u| u[row - 1]).sum::<f64>() * h * h;
        println!(
            "{:.5},{:.3e},{},{:.3},{:.4},{:.4},{:.1e},{}",
            r.time,
            r.dt,
            r.retries,
            r.endpoint_courant,
            force[0] / unit,
            force[1] / unit,
            outflow / (speed(r.time) * area) - 1.,
            r.projection.pressure.iterations
        );
    }
    let elapsed = start.elapsed().as_secs_f64();
    eprintln!(
        "{steps} steps in {elapsed:.1} s, {:.2} million cell steps/s",
        steps as f64 * grid.cell_len() as f64 / elapsed / 1e6
    );
    let [piston, plate] = impulse.map(|sum| sum / time / unit);
    eprintln!("force over the pressure of the piston speed: piston {piston:.3}, plate {plate:.3}");
    eprintln!(
        "loss from theory {loss:.3}, piston over theory {:.3}",
        piston / loss
    );
    Ok(())
}
