//! A jug tips over and pours its water into a cup.
//! Run with `cargo run --release --features parallel --example voxel_pour -- 4 2.5 80`.
use rheon::{
    CollisionMesh, GridGeometry, MeshPolicy, PressureSettings,
    voxel_material::{
        MaterialPair, MovingCutTank, PressureBackend, RigidWallVelocity, VoxelMaterialConfig,
        VoxelMaterialPhysics, VoxelMaterialState,
    },
};
use std::{error::Error, f64::consts::TAU, time::Instant};

const BOX: [f64; 3] = [0.24, 0.36, 0.12];
const WALL: f64 = 0.008;
/// Point on the rim of the jug that stays in place while it tips.
const LIP: [f64; 3] = [0.152, 0.235, 0.5 * BOX[2]];
const TIP_SECONDS: f64 = 1.5;

/// An open round vessel.
#[derive(Clone, Copy)]
struct Vessel {
    /// Axis position in x and z.
    axis: [f64; 2],
    /// Height of the inner floor.
    floor: f64,
    radius: f64,
    depth: f64,
}

const JUG: Vessel = Vessel {
    axis: [LIP[0] - WALL - 0.035, LIP[2]],
    floor: LIP[1] - 0.1,
    radius: 0.035,
    depth: 0.1,
};
const CUP: Vessel = Vessel {
    axis: [LIP[0] + 0.028, LIP[2]],
    floor: 0.028,
    radius: 0.04,
    depth: 0.082,
};
/// Depth of the water in the upright jug.
const FILL: f64 = 0.065;

impl Vessel {
    fn mesh(self, sides: usize) -> Result<CollisionMesh, Box<dyn Error>> {
        let (inner, outer) = (self.radius, self.radius + WALL);
        let (low, high) = (self.floor - WALL, self.floor + self.depth);
        let rings = [
            [outer, low],
            [outer, high],
            [inner, high],
            [inner, self.floor],
        ];
        let [x, z] = self.axis;
        let mut vertices = vec![[x, low, z], [x, self.floor, z]];
        for [r, y] in rings {
            vertices.extend((0..sides).map(|s| {
                let (sin, cos) = (TAU * (s as f64 + 0.3) / sides as f64).sin_cos();
                [x + r * cos, y, z + r * sin]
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
        let policy = MeshPolicy::TwoSidedSurface;
        Ok(CollisionMesh::new(vertices, faces, policy)?)
    }

    /// Whether a point of the upright vessel is inside, up to the middle of
    /// its walls.
    fn holds(self, [x, y, z]: [f64; 3]) -> bool {
        let r = (x - self.axis[0]).hypot(z - self.axis[1]);
        let floor = self.floor - 0.5 * WALL;
        r < self.radius + 0.5 * WALL && y > floor && y < self.floor + self.depth
    }
}

/// Tilt of the jug in radians.
fn tilt(t: f64, end: f64) -> f64 {
    let s = (t / TIP_SECONDS).clamp(0., 1.);
    end * s * s * (3. - 2. * s)
}

/// Water that a jug at rest holds at this tilt, if it was full before.
fn capacity(angle: f64) -> f64 {
    let (sin, cos) = angle.sin_cos();
    let n = 400;
    let step = 2. * JUG.radius / f64::from(n);
    let mut volume = 0.;
    for i in 0..n {
        for j in 0..n {
            let [a, b] = [i, j].map(|i| (f64::from(i) + 0.5) * step - JUG.radius);
            if a.hypot(b) < JUG.radius {
                // The surface is level with the inner edge of the rim.
                let depth = JUG.depth - (JUG.radius - a) * sin / cos;
                volume += depth.clamp(0., JUG.depth) * step * step;
            }
        }
    }
    volume
}

/// Water in the jug, in the cup, below the rim of the cup but outside of
/// it, and in the air.
fn measure(state: &VoxelMaterialState, angle: f64) -> [f64; 4] {
    let grid = state.geometry();
    let [nx, ny, _] = grid.counts();
    let h = grid.spacing();
    let volumes = state.cut_cell_geometry().map(|cut| cut.fluid_volumes());
    let (sin, cos) = angle.sin_cos();
    let mut parts = [0.; 4];
    for (id, &f) in state.liquid_fraction().iter().enumerate() {
        let volume = f * volumes.map_or(0., |v| v[id]);
        if volume == 0. {
            continue;
        }
        let [i, j, k] = [id % nx, id / nx % ny, id / (nx * ny)];
        let p = [i, j, k].map(|i| i as f64 + 0.5);
        let p: [f64; 3] = std::array::from_fn(|d| p[d] * h[d]);
        // Turn the point back to the upright jug.
        let [x, y] = [p[0] - LIP[0], p[1] - LIP[1]];
        let upright = [LIP[0] + x * cos - y * sin, LIP[1] + x * sin + y * cos, p[2]];
        let part = if JUG.holds(upright) {
            0
        } else if CUP.holds(p) {
            1
        } else if p[1] < CUP.floor {
            2
        } else {
            3
        };
        parts[part] += volume;
    }
    parts
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let (args, device) = match args.as_slice() {
        [args @ .., last] if last == "cuda" => (args, true),
        args => (args, false),
    };
    let [size, seconds, degrees] = args else {
        return Err("expected voxel size in mm, seconds, final tilt in degrees and [cuda]".into());
    };
    let h = 1e-3 * size.parse::<f64>()?;
    let seconds = seconds.parse::<f64>()?;
    let end = degrees.parse::<f64>()?.to_radians();
    let counts = BOX.map(|length| (length / h).round());
    if !(0.0015..=0.0041).contains(&h)
        || (0..3).any(|d| (counts[d] * h - BOX[d]).abs() > 1e-9)
        || !(seconds > 0. && seconds <= 20.)
        || !(0.1..=1.5).contains(&end)
    {
        return Err("choose 4, 3, 2.5 or 2 mm, at most 20 s and a tilt of 6 to 85 degrees".into());
    }
    let grid = GridGeometry::new(counts.map(|n| n as u64), [h; 3], [0.; 3])?;
    let [nx, ny, _] = grid.counts();
    let level = JUG.floor + FILL;
    let initial = (0..grid.cell_len())
        .map(|id| {
            let p = [id % nx, id / nx % ny, id / (nx * ny)].map(|i| (i as f64 + 0.5) * h);
            let depth = (level - (p[1] - 0.5 * h)) / h;
            if JUG.holds(p) {
                depth.clamp(0., 1.)
            } else {
                0.
            }
        })
        .collect::<Vec<_>>();
    let mut tank = MovingCutTank::new_with_fragmented_bodies(
        grid.clone(),
        MaterialPair::water_air(),
        &initial,
        VoxelMaterialConfig {
            gravity: [0., -9.81, 0.],
            pressure: PressureSettings {
                relative_residual: 1e-10,
                absolute_residual: 1e-14,
                // In 1/s. Slivers of water next to the walls divide a tiny
                // error of the flow by their volume.
                divergence_limit: 1e-3,
                max_iterations: 2000,
            },
            memory_limit: 12 << 30,
        },
        VoxelMaterialPhysics::default(),
        if device {
            PressureBackend::CudaMultigrid
        } else {
            PressureBackend::Multigrid
        },
        &[&JUG.mesh(48)?, &CUP.mesh(48)?],
    )?;
    if device {
        tank.enable_cuda_viscosity(16 << 30)?;
    }
    println!(
        "s,dt,retries,tilt_deg,jug_ml,cup_ml,spilled_ml,airborne_ml,water_error_ml,iterations"
    );
    let start = Instant::now();
    let mut steps = 0;
    let mut request = 0.25 * h;
    while seconds - tank.state().time() > 1e-9 {
        let t = tank.state().time();
        let limit = request.min(seconds - t);
        let r = tank.step_bodies_up_to(
            limit,
            |body, dt| {
                let spin = -(tilt(t + dt, end) - tilt(t, end)) / dt;
                RigidWallVelocity {
                    translation_m_s: [0.; 3],
                    angular_velocity_rad_s: [0., 0., if body == 0 { spin } else { 0. }],
                    pivot_m: LIP,
                }
            },
            |_| false,
        )?;
        // Adjust the request and not the accepted step. After a halved step
        // the next one then ends beyond the pose that failed. Repeating the
        // halved step would end there again.
        request = (request * if r.retries == 0 { 1.1 } else { 0.8 }).min(0.5 * h);
        steps += 1;
        let angle = tilt(r.time, end);
        let [jug, cup, spilled, air] = measure(tank.state(), angle).map(|v| 1e6 * v);
        println!(
            "{:.5},{:.3e},{},{:.3},{jug:.3},{cup:.3},{spilled:.3},{air:.3},{:.2e},{}",
            r.time,
            r.dt,
            r.retries,
            angle.to_degrees(),
            1e6 * r.cumulative_phase_errors_m3[0],
            r.projection.pressure.iterations
        );
    }
    let elapsed = start.elapsed().as_secs_f64();
    eprintln!(
        "{steps} steps in {elapsed:.1} s, {:.2} million cell steps/s\nA jug at rest holds {:.1} ml at the final tilt",
        steps as f64 * grid.cell_len() as f64 / elapsed / 1e6,
        1e6 * capacity(end)
    );
    Ok(())
}
