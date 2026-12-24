//! A top-loading washing machine: an agitator turns back and forth in an
//! open round tub of water.
//! Run with `cargo run --release --features parallel --example voxel_washer -- 64 1`.
use rheon::{
    Axis, CollisionMesh, GridGeometry, MeshPolicy, PressureSettings,
    voxel_material::{
        MaterialPair, MovingCutTank, PressureBackend, RigidWallVelocity, VoxelMaterialConfig,
        VoxelMaterialPhysics, VoxelMaterialState,
    },
};
use std::{
    error::Error,
    f64::consts::{FRAC_PI_2, TAU},
    time::Instant,
};

const BOX: [f64; 3] = [0.625, 0.5, 0.625];
const AXIS: [f64; 2] = [0.5 * BOX[0], 0.5 * BOX[2]];
const TUB_RADIUS: f64 = 0.241;
const TUB_WALL: f64 = 0.034;
const TUB_HEIGHT: [f64; 2] = [0.04, 0.42];
const WATER_LEVEL: f64 = 0.25;
const SWING: f64 = FRAC_PI_2;
const FREQUENCY: f64 = 0.75;

/// Closed surface of revolution about the vertical axis of the tub. The
/// profile runs counterclockwise in (radius, height) from the lower to the
/// upper point on the axis.
fn revolve(profile: &[[f64; 2]], sides: usize) -> Result<CollisionMesh, Box<dyn Error>> {
    let mut vertices = vec![
        [AXIS[0], profile[0][1], AXIS[1]],
        [AXIS[0], profile[profile.len() - 1][1], AXIS[1]],
    ];
    let rings = &profile[1..profile.len() - 1];
    for &[r, y] in rings {
        vertices.extend((0..sides).map(|s| {
            let (sin, cos) = (TAU * (s as f64 + 0.3) / sides as f64).sin_cos();
            [AXIS[0] + r * cos, y, AXIS[1] + r * sin]
        }));
    }
    let at = |ring: usize, s: usize| 2 + ring * sides + s % sides;
    let mut faces = Vec::new();
    for s in 0..sides {
        faces.push([0, at(0, s), at(0, s + 1)]);
        for ring in 1..rings.len() {
            let [a, b] = [at(ring - 1, s), at(ring - 1, s + 1)];
            let [c, d] = [at(ring, s), at(ring, s + 1)];
            faces.extend([[a, c, b], [b, c, d]]);
        }
        faces.push([1, at(rings.len() - 1, s + 1), at(rings.len() - 1, s)]);
    }
    Ok(CollisionMesh::new(
        vertices,
        faces,
        MeshPolicy::TwoSidedSurface,
    )?)
}

/// A post with four upright vanes at the given angle.
fn agitator(angle: f64) -> Result<CollisionMesh, Box<dyn Error>> {
    const HEIGHT: [f64; 2] = [0.125, 0.33];
    const VANE: [f64; 2] = [0.045, 0.165];
    const HALF: f64 = 0.018;
    let mut outline = Vec::new();
    for vane in 0..4 {
        let (sin, cos) = (angle + FRAC_PI_2 * f64::from(vane)).sin_cos();
        for [r, w] in [
            [VANE[0], -HALF],
            [VANE[1], -HALF],
            [VANE[1], HALF],
            [VANE[0], HALF],
        ] {
            outline.push([AXIS[0] + r * cos - w * sin, AXIS[1] + r * sin + w * cos]);
        }
    }
    let n = outline.len();
    let mut vertices = Vec::new();
    for y in HEIGHT {
        vertices.extend(outline.iter().map(|&[x, z]| [x, y, z]));
    }
    vertices.extend(HEIGHT.map(|y| [AXIS[0], y, AXIS[1]]));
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

struct Water {
    /// About the axis of the tub, in kg m²/s.
    angular_momentum: f64,
    kinetic_energy_j: f64,
    /// Volume outside the tub in m³.
    spilled: f64,
    top_m: f64,
}

fn measure(state: &VoxelMaterialState) -> Water {
    let grid = state.geometry();
    let [nx, ny, _] = grid.counts();
    let h = grid.spacing();
    let mut total = Water {
        angular_momentum: 0.,
        kinetic_energy_j: 0.,
        spilled: 0.,
        top_m: 0.,
    };
    let volumes = state.cut_cell_geometry().map(|cut| cut.fluid_volumes());
    let [u, v, w] = [Axis::X, Axis::Y, Axis::Z].map(|axis| state.velocity(axis));
    for (id, &f) in state.liquid_fraction().iter().enumerate() {
        let volume = f * volumes.map_or(0., |v| v[id]);
        if volume == 0. {
            continue;
        }
        let [i, j, k] = [id % nx, id / nx % ny, id / (nx * ny)];
        let x = (i as f64 + 0.5) * h[0] - AXIS[0];
        let z = (k as f64 + 0.5) * h[2] - AXIS[1];
        let a = i + (nx + 1) * (j + ny * k);
        let b = i + nx * (j + (ny + 1) * k);
        let speed = [
            0.5 * (u[a] + u[a + 1]),
            0.5 * (v[b] + v[b + nx]),
            0.5 * (w[id] + w[id + nx * ny]),
        ];
        let mass = 1000. * volume;
        total.angular_momentum += mass * (z * speed[0] - x * speed[2]);
        total.kinetic_energy_j += 0.5 * mass * speed.iter().map(|s| s * s).sum::<f64>();
        if x.hypot(z) > TUB_RADIUS + TUB_WALL {
            total.spilled += volume;
        }
        if f > 0.5 {
            total.top_m = total.top_m.max((j as f64 + f) * h[1]);
        }
    }
    total
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    // `cuda` also assembles the viscosity on the device.
    let (args, backend, device) = match args.as_slice() {
        [args @ .., last] if last == "cuda" => (args, PressureBackend::CudaMultigrid, true),
        [args @ .., last] if last == "cuda-mg" => (args, PressureBackend::CudaMultigrid, false),
        args => (args, PressureBackend::Multigrid, false),
    };
    let [cells, seconds] = args else {
        return Err("expected cells per metre, seconds and [cuda-mg|cuda]".into());
    };
    let n = cells.parse::<u32>()?;
    let seconds = seconds.parse::<f64>()?;
    if !((48..=256).contains(&n) && n.is_multiple_of(16) && seconds > 0. && seconds <= 20.) {
        return Err("choose a multiple of 16 from 48 to 256 cells/m and at most 20 s".into());
    }
    let counts = BOX.map(|length| (length * f64::from(n)).round() as u64);
    let grid = GridGeometry::new(counts, [1. / f64::from(n); 3], [0.; 3])?;
    let [lo, hi] = TUB_HEIGHT;
    let (inner, outer) = (TUB_RADIUS, TUB_RADIUS + TUB_WALL);
    let tub = revolve(
        &[
            [0., lo],
            [outer, lo],
            [outer, hi],
            [inner, hi],
            [inner, lo + TUB_WALL],
            [0., lo + TUB_WALL],
        ],
        48,
    )?;
    let offset = 0.13;
    let blades = agitator(offset)?;
    // Water fills the tub only. The surface lies on a grid plane.
    let [nx, ny, _] = grid.counts();
    let initial = (0..grid.cell_len())
        .map(|id| {
            let [i, j, k] =
                [id % nx, id / nx % ny, id / (nx * ny)].map(|i| (i as f64 + 0.5) / f64::from(n));
            let radius = (i - AXIS[0]).hypot(k - AXIS[1]);
            let inside = radius < TUB_RADIUS + 0.5 * TUB_WALL && j > lo + 0.5 * TUB_WALL;
            f64::from(u8::from(inside && j < WATER_LEVEL))
        })
        .collect::<Vec<_>>();
    let mut tank = MovingCutTank::new_with_fragmented_bodies(
        grid.clone(),
        MaterialPair::water_air(),
        &initial,
        VoxelMaterialConfig {
            gravity: [0., -9.81, 0.],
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
        &[&tub, &blades],
    )?;
    if device {
        tank.enable_cuda_viscosity(16 << 30)?;
    }
    let angle = |t: f64| 0.5 * SWING * (1. - (TAU * FREQUENCY * t).cos());
    println!(
        "s,dt,retries,angle_rad,angular_momentum_kg_m2_s,kinetic_energy_j,torque_n_m,power_w,top_m,spilled_m3,water_error_m3,iterations"
    );
    let start = Instant::now();
    let mut steps = 0;
    let longest = 0.25 / f64::from(n);
    let mut request = longest;
    while seconds - tank.state().time() > 1e-9 {
        let t = tank.state().time();
        let limit = request.min(seconds - t);
        let r = tank.step_bodies_up_to(
            limit,
            |body, dt| {
                if body == 0 {
                    return RigidWallVelocity::STATIONARY;
                }
                RigidWallVelocity {
                    translation_m_s: [0.; 3],
                    angular_velocity_rad_s: [0., -(angle(t + dt) - angle(t)) / dt, 0.],
                    pivot_m: [AXIS[0], 0., AXIS[1]],
                }
            },
            |_| false,
        )?;
        request = r.next_dt(longest);
        steps += 1;
        let water = measure(tank.state());
        // Load of the water on the agitator, and the power that drives it.
        let load = tank.body_loads()[1];
        println!(
            "{:.6},{:.3e},{},{:.5},{:.5},{:.5},{:.4},{:.4},{:.4},{:.3e},{:.2e},{}",
            r.time,
            r.dt,
            r.retries,
            angle(r.time),
            water.angular_momentum,
            water.kinetic_energy_j,
            load.total().torque_n_m[1],
            -load.power_w(),
            water.top_m,
            water.spilled,
            r.cumulative_phase_errors_m3[0],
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
