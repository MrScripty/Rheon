//! Flow between a turning cylinder and a round bore.
//! Run with `cargo run --release --features parallel --example voxel_couette -- 16 20 limited 20`,
//! or with turbulent flow as `-- 16 8000 limited 40 2 eddies`.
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

/// Torque of turbulent flow over that of laminar flow, from the measurements of
/// Wendt (1933). Holds for Reynolds numbers of 400 to 100,000.
fn measured(reynolds: f64) -> f64 {
    let eta = RADII[0] / RADII[1];
    let (factor, power) = if reynolds < 1e4 {
        (1.45, 1.5)
    } else {
        (0.23, 1.7)
    };
    // Both are torques per length over density and squared viscosity.
    let torque = factor * eta.powf(1.5) / (1. - eta).powf(1.75) * reynolds.powf(power);
    let laminar = 4. * PI * reynolds * eta / ((1. - eta) * (1. - eta * eta));
    torque / laminar
}

/// Reproducible number between -1 and 1 for each face.
fn noise(axis: Axis, p: [usize; 3]) -> f64 {
    let mut x = p.iter().fold(axis as u64 + 1, |x, &i| x << 16 | i as u64);
    for factor in [0xbf58_476d_1ce4_e5b9, 0x94d0_49bb_1331_11eb_u64] {
        x = (x ^ x >> 30).wrapping_mul(factor);
        x ^= x >> 31;
    }
    x as f64 / u64::MAX as f64 * 2. - 1.
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let ([cells, reynolds, transport, seconds], turbulent) = match args.as_slice() {
        [a, b, c, d] => ([a, b, c, d], None),
        [a, b, c, d, height, model] => ([a, b, c, d], Some((height, model))),
        _ => {
            return Err(
                "expected cells per gap, Reynolds number, donor or limited, seconds, \
                        [gaps of height, eddies or plain]"
                    .into(),
            );
        }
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
        || !(0.1..=1e5).contains(&reynolds)
        || !(0.1..=1000.).contains(&end)
    {
        return Err("choose 4 to 64 cells (a multiple of 4), Re 0.1 to 1e5, 0.1 to 1000 s".into());
    }
    let layers = match turbulent {
        Some((height, _)) => n * height.parse::<u32>()?.clamp(1, 8),
        None => 4,
    };
    let gap = RADII[1] - RADII[0];
    let h = gap / f64::from(n);
    let depth = f64::from(layers) * h;
    let across = (WIDTH / h).round() as u64;
    let grid = GridGeometry::new([across, across, layers.into()], [h; 3], [0.; 3])?;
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
    match turbulent.map(|(_, model)| model.as_str()) {
        Some("eddies") => tank.enable_large_eddies(0.5)?,
        None | Some("plain") => {}
        _ => return Err("choose eddies or plain".into()),
    }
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
    if turbulent.is_some() {
        // The middle of a turbulent flow has about the same angular momentum
        // everywhere. Pairs of vortices and noise start the turbulence.
        let state = tank.state().geometry().clone();
        tank.initialize_body_velocities(&[turning, still], |axis, p| {
            let Some([x, y, z]) = state.face_position(axis, p) else {
                return 0.;
            };
            let [x, y] = [x - CENTER[0], y - CENTER[1]];
            let r = x.hypot(y);
            let across = (PI * (r - RADII[0]) / gap).sin();
            let [out, around] = [0.1 * across * (PI * z / gap).cos(), 0.5 * RADII[0] / r];
            let mean = match axis {
                Axis::X => (out * x - around * y) / r,
                Axis::Y => (out * y + around * x) / r,
                Axis::Z => 0.,
            };
            mean + 0.1 * noise(axis, p)
        })?;
        eprintln!("measured torque: {:.3} of laminar flow", measured(reynolds));
    }
    println!("s,steps,rotor_torque,bore_torque,rotor_friction,bore_friction,speed_error");
    let mut request = 0.1 * h;
    let mut steps = 0;
    let mut mean = [0.; 5];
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
        for (body, load) in loads.iter().enumerate() {
            mean[body] += r.dt * load.total().torque_n_m[2] / torque;
            mean[body + 2] += r.dt * load.viscosity.torque_n_m[2] / torque;
        }
        mean[4] += r.dt;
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
        if let Some(eddies) = tank.eddy_viscosity() {
            eprintln!(
                "{:.3}: eddy viscosity {:.2}, at most {:.1} of the fluid's",
                r.time,
                eddies.mean_m2_s / viscosity,
                eddies.max_m2_s / viscosity
            );
        }
        println!(
            "{:.3},{steps},{:.4},{:.4},{:.4},{:.4},{:.4}",
            r.time,
            -mean[0] / mean[4],
            mean[1] / mean[4],
            -mean[2] / mean[4],
            mean[3] / mean[4],
            (errors[0] / errors[1]).sqrt()
        );
        mean = [0.; 5];
    }
    Ok(())
}
