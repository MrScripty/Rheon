//! Laminar flow through a round pipe that suddenly doubles its diameter.
//! Run with `cargo run --release --features parallel --example voxel_pipe -- 16 50 40`.
use rheon::{
    Axis, CollisionMesh, GridGeometry, MeshPolicy, PressureSettings,
    voxel_material::{
        CrossingBodies, Inflow, MaterialPair, MaterialProperties, MomentumTransport, MovingCutTank,
        OpenFace, PressureBackend, RigidWallVelocity, VoxelMaterialConfig, VoxelMaterialPhysics,
        VoxelMaterialState,
    },
};
use std::{
    error::Error,
    f64::consts::{PI, TAU},
    time::Instant,
};

// Lengths in diameters of the narrow pipe. Its mean speed and the density
// are 1. Only a quarter is simulated, with the axis along an edge of the tank.
const RADII: [f64; 2] = [0.5, 1.];
/// Size of the tank across the pipe.
const WIDTH: f64 = 1.125;
/// Open space before and after the pipe.
const CLEAR: f64 = 0.25;

/// A square block with a stepped bore along X between three positions.
fn bore([start, step, end]: [f64; 3]) -> Result<CollisionMesh, Box<dyn Error>> {
    const SIDES: usize = 64;
    let pitch = TAU / SIDES as f64;
    // The polygons have the area of the circles.
    let round = (pitch / pitch.sin()).sqrt();
    let outside = WIDTH + 0.25;
    let mut vertices = Vec::new();
    // Rings around the block and along the bore, in the order of the flow.
    for (x, radius) in [
        (start, None),
        (start, Some(RADII[0])),
        (step, Some(RADII[0])),
        (step, Some(RADII[1])),
        (end, Some(RADII[1])),
        (end, None),
    ] {
        for k in 0..SIDES {
            let (sin, cos) = (pitch * k as f64).sin_cos();
            // Rays from the axis also place the corners of the square.
            let r = radius.map_or(outside / sin.abs().max(cos.abs()), |r| r * round);
            vertices.push([x, r * cos, r * sin]);
        }
    }
    let rings = vertices.len() / SIDES;
    let mut faces = Vec::new();
    for ring in 0..rings {
        for k in 0..SIDES {
            let next = (k + 1) % SIDES;
            let after = SIDES * ((ring + 1) % rings);
            let ring = SIDES * ring;
            let [a, b, c, d] = [ring + k, ring + next, after + next, after + k];
            faces.extend([[a, b, c], [a, c, d]]);
        }
    }
    let policy = MeshPolicy::TwoSidedSurface;
    Ok(CollisionMesh::new(vertices, faces, policy)?)
}

/// Mean pressure near the axis in one layer of voxels across the pipe.
fn pressure(state: &VoxelMaterialState, x: f64) -> Option<f64> {
    let grid = state.geometry();
    let [_, ny, nz] = grid.counts();
    let i = (x / grid.spacing()[0]) as usize;
    let values = state.pressure()?;
    let mut sum = [0.; 2];
    for (j, k) in (0..nz).flat_map(|k| (0..ny).map(move |j| (j, k))) {
        let [_, y, z] = grid.cell_position([i, j, k])?;
        if y.hypot(z) < 0.5 * RADII[0] {
            sum[0] += 1.;
            sum[1] += values[grid.cell_index([i, j, k])?];
        }
    }
    Some(sum[1] / sum[0])
}

/// Slope of the axial speed at the wall of the wide pipe, from a parabola
/// through the samples in the layers next to it.
fn wall_slope(state: &VoxelMaterialState, i: usize) -> Option<f64> {
    let grid = state.geometry();
    let h = grid.spacing()[0];
    let [_, ny, nz] = grid.counts();
    let speed = state.velocity(Axis::X);
    let mut m = [0.; 5];
    for (j, k) in (0..nz).flat_map(|k| (0..ny).map(move |j| (j, k))) {
        let [_, y, z] = grid.face_position(Axis::X, [i, j, k])?;
        let s = (RADII[1] - y.hypot(z)) / h;
        // Nearer faces can be cut by the wall.
        if (0.75..3.5).contains(&s) {
            let u = speed[grid.face_index(Axis::X, [i, j, k])?];
            for (m, v) in m
                .iter_mut()
                .zip([s * s, s.powi(3), s.powi(4), s * u, s * s * u])
            {
                *m += v;
            }
        }
    }
    Some((m[3] * m[2] - m[4] * m[1]) / (m[0] * m[2] - m[1] * m[1]) / h)
}

/// Distance from the step to the end of the backward flow at the wall.
fn reattachment(state: &VoxelMaterialState, step: f64, end: f64) -> Option<f64> {
    let h = state.geometry().spacing()[0];
    // A weak second eddy can fill the corner, so search from the far end.
    let [first, last] = [step + 2. * h, end - 2. * h].map(|x| (x / h).round() as usize);
    let mut after = wall_slope(state, last)?;
    for i in (first..last).rev() {
        let slope = wall_slope(state, i)?;
        if slope < 0. && after >= 0. {
            return Some((i as f64 + slope / (slope - after)) * h - step);
        }
        after = slope;
    }
    None
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let (args, backend) = match args.as_slice() {
        [args @ .., last] if last == "cuda" => (args, PressureBackend::CudaMultigrid),
        args => (args, PressureBackend::Multigrid),
    };
    let [cells, reynolds, seconds] = args else {
        return Err("expected cells per diameter, Reynolds number, seconds and [cuda]".into());
    };
    let n = cells.parse::<u32>()?;
    let reynolds = reynolds.parse::<f64>()?;
    let end = seconds.parse::<f64>()?;
    if !((8..=64).contains(&n) && n.is_multiple_of(8))
        || !(20. ..=200.).contains(&reynolds)
        || !(1. ..=1000.).contains(&end)
    {
        return Err(
            "choose 8 to 64 cells (a multiple of 8), a Reynolds number of 20 to 200 and 1 to 1000 s"
                .into(),
        );
    }
    let h = 1. / f64::from(n);
    // Both parts grow with the Reynolds number, in steps of whole voxels.
    let eighths = |length: f64| (8. * length).ceil() / 8.;
    let step = CLEAR + eighths((0.08 * reynolds).max(2.));
    let outlet = step + eighths((0.1 * reynolds).max(3.));
    let size = [outlet + CLEAR, WIDTH, WIDTH];
    let grid = GridGeometry::new(
        size.map(|length| (length * f64::from(n)).round() as u64),
        [h; 3],
        [0.; 3],
    )?;
    let mesh = bore([CLEAR, step, outlet])?;
    let inflow = Inflow {
        liquid_fraction: 1.,
        temperature_kelvin: 293.15,
    };
    // A quarter of the flow enters through the whole end of the tank.
    let flow = 0.25 * PI * RADII[0].powi(2);
    let mut physics = VoxelMaterialPhysics::default();
    physics.open_boundaries.0[0] = [
        Some(OpenFace::VelocityInlet {
            speed_m_s: flow / WIDTH.powi(2),
            inflow,
        }),
        Some(OpenFace::Pressure {
            pressure_pa: 0.,
            inflow,
        }),
    ];
    let fluid = MaterialProperties::new(1., 1. / reynolds)?;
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
        physics,
        backend,
        CrossingBodies {
            meshes: &[&mesh],
            crossed: [[false; 2], [true; 2], [true; 2]],
        },
    )?;
    tank.set_momentum_transport(MomentumTransport::LimitedLinear)?;
    let still = RigidWallVelocity {
        translation_m_s: [0.; 3],
        angular_velocity_rad_s: [0.; 3],
        pivot_m: [0.; 3],
    };
    // Pressure gradient of a developed flow, by Hagen and Poiseuille.
    let gradient = 32. / reynolds;
    println!("s,steps,axis_speed,gradient,gradient_ratio,reattachment");
    let start = Instant::now();
    let longest = 0.25 * h;
    let mut request = 0.1 * h;
    let mut steps = 0;
    let mut printed = 0.;
    while end - tank.state().time() > 1e-9 * end {
        let limit = request.min(end - tank.state().time());
        let r = tank.step_up_to(limit, |_| still, |_| false)?;
        request = r.next_dt(longest);
        steps += 1;
        let done = end - r.time <= 1e-9 * end;
        if r.time < printed + 0.5 && !done {
            continue;
        }
        printed = r.time;
        let state = tank.state();
        // Between 1.25 and 0.25 diameters before the step.
        let [a, b] = [1.25, 0.25].map(|x| pressure(state, step - x + 0.5 * h));
        let drop = a.zip(b).map(|(a, b)| a - b).ok_or("no pressure")?;
        let face = grid
            .face_index(Axis::X, [((step - 0.25) / h).round() as usize, 0, 0])
            .ok_or("outside of the grid")?;
        let speed = state.velocity(Axis::X)[face];
        let length = reattachment(state, step, outlet).map_or("none".into(), |x| {
            format!("{:.4}", x / (RADII[1] - RADII[0]))
        });
        println!(
            "{:.3},{steps},{speed:.4},{drop:.5},{:.4},{length}",
            r.time,
            drop / gradient
        );
    }
    let elapsed = start.elapsed().as_secs_f64();
    eprintln!(
        "{steps} steps in {elapsed:.1} s, {:.2} million cell steps/s",
        steps as f64 * grid.cell_len() as f64 / elapsed / 1e6
    );
    eprintln!(
        "Reference: axis speed 2, gradient {gradient:.4}, reattachment {:.3} step heights",
        0.0876 * reynolds
    );
    Ok(())
}
