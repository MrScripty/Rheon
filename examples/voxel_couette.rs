//! Flow between a turning cylinder and a round bore.
//! Run with `cargo run --release --features parallel --example voxel_couette -- 16 20 limited 20`.
use rheon::{
    Axis, CollisionMesh, GridGeometry, MeshPolicy, PressureSettings,
    voxel_material::{
        CrossingBodies, MaterialPair, MaterialProperties, MomentumTransport, MovingCutTank,
        PressureBackend, RigidWallVelocity, VoxelMaterialConfig, VoxelMaterialPhysics,
    },
};
use std::{
    error::Error,
    f64::consts::{PI, TAU},
};

/// Radii of the cylinder and the bore. The surface of the cylinder moves at a
/// speed of 1 and the fluid has a density of 1.
const RADII: [f64; 2] = [0.5, 1.];
const SPIN: f64 = 1. / RADII[0];
/// Size of the tank across the axis. The center is off every grid plane.
const WIDTH: f64 = 2.25;
const CENTER: [f64; 2] = [1.13, 1.118];
const LAYERS: u32 = 4;
const SIDES: usize = 128;

/// Prism between rings of points around the axis, as wide as a circle of the
/// same area.
fn prism(rings: &[(f64, [f64; 2])]) -> Result<CollisionMesh, Box<dyn Error>> {
    let mut vertices = Vec::new();
    for &(z, [radius, square]) in rings {
        for k in 0..SIDES {
            let (sin, cos) = (TAU * k as f64 / SIDES as f64).sin_cos();
            let pitch = TAU / SIDES as f64;
            let round = radius * (pitch / pitch.sin()).sqrt();
            let r = if square > 0. {
                square / sin.abs().max(cos.abs())
            } else {
                round
            };
            vertices.push([CENTER[0] + r * cos, CENTER[1] + r * sin, z]);
        }
    }
    let mut faces = Vec::new();
    let count = rings.len();
    let closed = count == 4;
    for ring in 0..if closed { count } else { count - 1 } {
        for k in 0..SIDES {
            let next = (k + 1) % SIDES;
            let [ring, after] = [ring, (ring + 1) % count].map(|r| r * SIDES);
            let [a, b, c, d] = [ring + k, ring + next, after + next, after + k];
            faces.extend([[a, b, c], [a, c, d]]);
        }
    }
    if !closed {
        for k in 1..SIDES - 1 {
            faces.push([0, k + 1, k]);
            faces.push([SIDES, SIDES + k, SIDES + k + 1]);
        }
    }
    Ok(CollisionMesh::new(
        vertices,
        faces,
        MeshPolicy::TwoSidedSurface,
    )?)
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let [cells, reynolds, transport, seconds] = args.as_slice() else {
        return Err("expected cells per gap, Reynolds number, donor or limited, seconds".into());
    };
    let n = cells.parse::<u32>()?;
    let reynolds = reynolds.parse::<f64>()?;
    let transport = match transport.as_str() {
        "donor" => MomentumTransport::DonorCell,
        "limited" => MomentumTransport::LimitedLinear,
        _ => return Err("choose donor or limited".into()),
    };
    let end = seconds.parse::<f64>()?;
    if !((4..=64).contains(&n) && n.is_multiple_of(4))
        || !(0.1..=1000.).contains(&reynolds)
        || !(0.1..=1000.).contains(&end)
    {
        return Err("choose 4 to 64 cells (a multiple of 4), Re 0.1 to 1000, 0.1 to 1000 s".into());
    }
    let gap = RADII[1] - RADII[0];
    let h = gap / f64::from(n);
    let depth = f64::from(LAYERS) * h;
    let across = (WIDTH / h).round() as u64;
    let grid = GridGeometry::new([across, across, LAYERS.into()], [h; 3], [0.; 3])?;
    let [low, high] = [-depth, 2. * depth];
    let rotor = prism(&[(low, [RADII[0], 0.]), (high, [RADII[0], 0.])])?;
    let outside = 0.5 * WIDTH + 0.25;
    let bore = prism(&[
        (low, [0., outside]),
        (high, [0., outside]),
        (high, [RADII[1], 0.]),
        (low, [RADII[1], 0.]),
    ])?;
    let viscosity = gap / reynolds;
    let fluid = MaterialProperties::new(1., viscosity)?;
    let mut tank = MovingCutTank::new_with_crossing_bodies(
        grid.clone(),
        MaterialPair::new(fluid, fluid),
        &vec![1.; grid.cell_len()],
        VoxelMaterialConfig {
            gravity: [0.; 3],
            pressure: PressureSettings {
                relative_residual: 1e-8,
                absolute_residual: 1e-12,
                divergence_limit: 1e-5,
                max_iterations: 2000,
            },
            memory_limit: 12 << 30,
        },
        VoxelMaterialPhysics::default(),
        PressureBackend::Multigrid,
        CrossingBodies {
            meshes: &[&rotor, &bore],
            crossed: [[true; 2]; 3],
        },
    )?;
    tank.set_momentum_transport(transport)?;
    let still = RigidWallVelocity {
        translation_m_s: [0.; 3],
        angular_velocity_rad_s: [0.; 3],
        pivot_m: [CENTER[0], CENTER[1], 0.],
    };
    let turning = RigidWallVelocity {
        angular_velocity_rad_s: [0., 0., SPIN],
        ..still
    };
    let [a, b] = RADII.map(|r| r * r);
    let torque = 4. * PI * viscosity * SPIN * depth / (1. / a - 1. / b);
    println!("s,steps,rotor_torque,bore_torque,speed_error");
    let mut request = 0.1 * h;
    let mut steps = 0;
    let mut mean = [0.; 3];
    let mut printed = 0.;
    while end - tank.state().time() > 1e-9 * end {
        let limit = request.min(end - tank.state().time());
        let r = tank.step_bodies_up_to(
            limit,
            |body, _| if body == 0 { turning } else { still },
            |_| false,
        )?;
        request = r.next_dt(0.5 * h);
        steps += 1;
        let done = end - r.time <= 1e-9 * end;
        let loads = tank.body_loads();
        for (sum, load) in mean.iter_mut().zip(loads) {
            *sum += r.dt * load.total().torque_n_m[2] / torque;
        }
        mean[2] += r.dt;
        if r.time < printed + 0.05 * end && !done {
            continue;
        }
        printed = r.time;
        // Exact speed around the axis, a r + b / r.
        let slope = SPIN * a / (a - b);
        let state = tank.state();
        let mut errors = [0.; 2];
        for (d, axis) in [Axis::X, Axis::Y].into_iter().enumerate() {
            let [nx, ny, nz] = grid.face_counts(axis);
            for i in 0..nx * ny * nz {
                let p = [i % nx, i / nx % ny, i / (nx * ny)];
                let x = grid.face_position(axis, p).ok_or("no face")?;
                let [x, y] = [x[0] - CENTER[0], x[1] - CENTER[1]];
                let r = x.hypot(y);
                if r > RADII[0] + h && r < RADII[1] - h {
                    let speed = slope * (1. - b / (r * r));
                    let exact = if d == 0 { -y * speed } else { x * speed };
                    let error = state.velocity(axis)[i] - exact;
                    errors[0] += error * error;
                    errors[1] += exact * exact;
                }
            }
        }
        println!(
            "{:.3},{steps},{:.4},{:.4},{:.4}",
            r.time,
            -mean[0] / mean[2],
            mean[1] / mean[2],
            (errors[0] / errors[1]).sqrt()
        );
        mean = [0.; 3];
    }
    Ok(())
}
