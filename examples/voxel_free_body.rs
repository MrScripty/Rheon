//! Rigid bodies carried by water and air in a closed tank.
//! Run with `cargo run --release --features parallel --example voxel_free_body -- ball 32 1`.
//! `ball` drops a sphere at 60% of the density of water from above the
//! surface. `raft` releases a listing raft with an off-centre load. `hull`
//! launches a listing V-shaped boat hull with an off-centre load.
use rheon::{
    CollisionMesh, GridGeometry, MeshPolicy, PressureSettings,
    voxel_material::{
        ForceTorque, FreeBody, MaterialPair, MovingCutTank, PressureBackend, VoxelMaterialConfig,
        VoxelMaterialPhysics,
    },
};
use std::{error::Error, time::Instant};

const GRAVITY: f64 = 9.81;

/// Latitude and longitude sphere with triangular caps.
fn ball(center: [f64; 3], radius: f64) -> Result<CollisionMesh, Box<dyn Error>> {
    use std::f64::consts::{PI, TAU};
    let (rings, sides) = (11, 24);
    let mut vertices = vec![[center[0], center[1] - radius, center[2]]];
    for ring in 1..=rings {
        let polar = PI * ring as f64 / (rings + 1) as f64;
        for side in 0..sides {
            let turn = TAU * side as f64 / sides as f64;
            vertices.push([
                center[0] + radius * polar.sin() * turn.cos(),
                center[1] - radius * polar.cos(),
                center[2] + radius * polar.sin() * turn.sin(),
            ]);
        }
    }
    let top = vertices.len();
    vertices.push([center[0], center[1] + radius, center[2]]);
    let mut faces = Vec::new();
    for side in 0..sides {
        let next = (side + 1) % sides;
        faces.push([0, 1 + side, 1 + next]);
        for ring in 0..rings - 1 {
            let [a, b] = [side, next].map(|s| 1 + ring * sides + s);
            let [c, d] = [a + sides, b + sides];
            faces.extend([[a, c, b], [b, c, d]]);
        }
        let last = 1 + (rings - 1) * sides;
        faces.push([last + side, top, last + next]);
    }
    Ok(CollisionMesh::new(
        vertices,
        faces,
        MeshPolicy::TwoSidedSurface,
    )?)
}

/// Rectangular raft rolled about its long X axis.
fn raft(center: [f64; 3], half: [f64; 3], roll: f64) -> Result<CollisionMesh, Box<dyn Error>> {
    let (s, c) = roll.sin_cos();
    let vertices = (0..8)
        .map(|i| {
            let [x, y, z]: [f64; 3] =
                std::array::from_fn(|d| if i >> d & 1 == 0 { -half[d] } else { half[d] });
            [
                center[0] + x,
                center[1] + c * y - s * z,
                center[2] + s * y + c * z,
            ]
        })
        .collect();
    let faces = vec![
        [0, 4, 6],
        [0, 6, 2],
        [1, 3, 7],
        [1, 7, 5],
        [0, 1, 5],
        [0, 5, 4],
        [2, 6, 7],
        [2, 7, 3],
        [0, 2, 3],
        [0, 3, 1],
        [4, 5, 7],
        [4, 7, 6],
    ];
    Ok(CollisionMesh::new(
        vertices,
        faces,
        MeshPolicy::TwoSidedSurface,
    )?)
}

/// Extruded V section with a pointed bow, rolled about its long X axis.
fn hull(center: [f64; 3], roll: f64) -> Result<CollisionMesh, Box<dyn Error>> {
    let section = |x: f64, w: f64| {
        [
            [x, 0.05, -w],
            [x, 0.05, w],
            [x, -0.05, 0.35 * w],
            [x, -0.05, -0.35 * w],
        ]
    };
    let mut points = Vec::new();
    points.extend(section(-0.25, 0.11));
    points.extend(section(0.12, 0.11));
    points.extend([[0.28, 0.05, 0.], [0.2, -0.05, 0.]]);
    let (s, c) = roll.sin_cos();
    let vertices = points
        .into_iter()
        .map(|[x, y, z]| {
            [
                center[0] + x,
                center[1] + c * y - s * z,
                center[2] + s * y + c * z,
            ]
        })
        .collect();
    let mut faces = vec![
        [0, 1, 2],
        [0, 2, 3],
        [4, 8, 5],
        [7, 6, 9],
        [5, 8, 9],
        [5, 9, 6],
        [8, 4, 7],
        [8, 7, 9],
    ];
    for i in 0..4 {
        let j = (i + 1) % 4;
        faces.extend([[i, i + 4, j + 4], [i, j + 4, j]]);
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
        [args @ .., last] if last == "cuda-mg" => (args, PressureBackend::CudaMultigrid),
        args => (args, PressureBackend::Multigrid),
    };
    let [case, cells, seconds] = args else {
        return Err("expected ball, raft or hull, cells per metre, seconds and [cuda-mg]".into());
    };
    let n = cells.parse::<u64>()?;
    let seconds = seconds.parse::<f64>()?;
    if !((16..=128).contains(&n) && seconds > 0. && seconds <= 20.) {
        return Err("choose 16 to 128 cells/m and at most 20 s".into());
    }
    let (mesh, density, load) = match case.as_str() {
        "ball" => (ball([0.5, 0.72, 0.5], 0.12)?, 600., 0.),
        "raft" => (raft([0.5, 0.5, 0.5], [0.25, 0.06, 0.2], 0.1)?, 500., 0.01),
        "hull" => (hull([0.5, 0.52, 0.5], 0.2)?, 400., 0.02),
        _ => return Err("choose ball, raft or hull".into()),
    };
    let grid = GridGeometry::new([n; 3], [1. / n as f64; 3], [0.; 3])?;
    let mut tank = MovingCutTank::new_with_fragmented_shell(
        grid.clone(),
        MaterialPair::water_air(),
        &vec![1.; grid.cell_len()],
        VoxelMaterialConfig {
            gravity: [0., -GRAVITY, 0.],
            pressure: PressureSettings {
                relative_residual: 1e-9,
                absolute_residual: 1e-12,
                divergence_limit: 1e-5,
                max_iterations: 2000,
            },
            memory_limit: 4 << 30,
        },
        VoxelMaterialPhysics::default(),
        backend,
        &mesh,
    )?;
    tank.initialize_liquid_half_space([0., 1., 0.], 0.5)?;
    let mut body = FreeBody::uniform(&mesh, density)?;
    let weight = body.mass_kg * GRAVITY;
    println!(
        "s,dt,x_m,y_m,z_m,u_m_s,v_m_s,w_m_s,roll_rad_s,yaw_rad_s,pitch_rad_s,lift_over_weight,water_error_m3,iterations"
    );
    let start = Instant::now();
    let mut steps = 0;
    while tank.state().time() < seconds {
        let limit = (0.25 / n as f64).min(seconds - tank.state().time());
        if limit < 1e-9 {
            break;
        }
        // A passenger at a constant offset in Z rolls the raft or hull.
        let r = tank.step_free_body_up_to(
            limit,
            &mut body,
            |_, _| ForceTorque {
                force_n: [0.; 3],
                torque_n_m: [load * weight, 0., 0.],
            },
            |_| false,
        )?;
        steps += 1;
        let ([x, y, z], [u, v, w]) = (body.center_m, body.velocity_m_s);
        let [a, b, c] = body.angular_velocity_rad_s;
        let lift = r.pressure.force_n[1] + r.hydrostatic.force_n[1] + r.viscosity.force_n[1];
        println!(
            "{:.6},{:.3e},{x:.6},{y:.6},{z:.6},{u:.5},{v:.5},{w:.5},{a:.5},{b:.5},{c:.5},{:.5},{:.2e},{}",
            r.fluid.time,
            r.fluid.dt,
            lift / weight,
            r.fluid.cumulative_phase_errors_m3[0],
            r.fluid.projection.pressure.iterations
        );
    }
    let elapsed = start.elapsed().as_secs_f64();
    eprintln!(
        "{steps} steps in {elapsed:.1} s, {:.2} million cell steps/s",
        steps as f64 * grid.cell_len() as f64 / elapsed / 1e6
    );
    Ok(())
}
