//! A centrifugal pump: a wheel with six straight blades turns in a casing
//! with a suction slot, an eye and a spiral that leads to the outlet.
//! Run with `cargo run --release --features parallel --example voxel_pump -- 48 0.5 4`.
use rheon::{
    CollisionMesh, GridGeometry, MeshPolicy, PressureSettings,
    voxel_material::{
        CrossingBodies, Inflow, MaterialPair, MomentumTransport, MovingCutTank, OpenFace,
        PressureBackend, RigidWallVelocity, VoxelMaterialConfig, VoxelMaterialPhysics,
    },
};
use std::{error::Error, f64::consts::TAU, time::Instant};

type P2 = [f64; 2];

/// In m. The wheel turns about the origin of the plan view.
const WHEEL_RADIUS: f64 = 0.05;
const BLADE_INNER_RADIUS: f64 = 0.024;
const BLADE_HEIGHT: f64 = 0.0125;
const BLADE_THICKNESS: f64 = 0.004;
const BLADES: usize = 6;
const DISC: f64 = 0.004;
const SHAFT_RADIUS: f64 = 0.01;
const EYE_RADIUS: f64 = 0.021;
const SLOT_RADIUS: f64 = 0.025;
/// Radius of the casing at the tongue and its growth over one turn.
const SPIRAL: [f64; 2] = [0.0575, 0.024];
/// Extent of the tank in plan and height.
const LOW: [f64; 3] = [-0.1, -0.0875, 0.];
const HIGH: [f64; 3] = [0.125, 0.0875, 0.05];
/// Ends of the block that holds all passages.
const BLOCK: P2 = [-0.0875, 0.1125];
/// Top of the slot and of the plate with the eye.
const LEVELS: P2 = [0.015, 0.021];
/// Lower edge of the blades and top of the disc that carries them.
const WHEEL: P2 = [0.0255, 0.0255 + BLADE_HEIGHT + DISC];
/// Length of the parts that pass through a wall.
const BEYOND: f64 = 0.02;
const TURNS_PER_SECOND: f64 = 25.;
const GRAVITY: f64 = 9.81;

fn area([a, b, c]: [P2; 3]) -> f64 {
    0.5 * ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]))
}

/// Triangles of a counterclockwise polygon. The best-shaped ear goes first,
/// so that points along a straight edge do not leave flat triangles.
fn triangulate(points: &[P2], mut ring: Vec<usize>) -> Result<Vec<[usize; 3]>, Box<dyn Error>> {
    let mut out = Vec::new();
    while ring.len() > 2 {
        let n = ring.len();
        let quality = |k: usize| {
            let ids = [ring[(k + n - 1) % n], ring[k], ring[(k + 1) % n]];
            let t = ids.map(|i| points[i]);
            let size = area(t);
            let blocked = ring.iter().any(|&i| {
                let p = points[i];
                let corner = t.contains(&p);
                !corner && (0..3).all(|e| area([t[e], t[(e + 1) % 3], p]) >= -1e-15)
            });
            let longest = (0..3)
                .map(|e| {
                    let [a, b] = [t[e], t[(e + 1) % 3]];
                    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)
                })
                .fold(0., f64::max);
            (size > 1e-12 && !blocked).then_some((size / longest, k, ids))
        };
        let best = (0..n)
            .filter_map(quality)
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .ok_or("cannot triangulate this outline")?;
        out.push(best.2);
        ring.remove(best.1);
    }
    Ok(out)
}

/// One ring around the area between a counterclockwise outline and a hole,
/// joined at the closest pair of points.
fn with_hole(points: &[P2], outline: &[usize], hole: &[usize]) -> Vec<usize> {
    let pairs = (0..outline.len()).flat_map(|a| (0..hole.len()).map(move |b| (a, b)));
    let distance = |&(a, b): &(usize, usize)| {
        let [p, q] = [points[outline[a]], points[hole[b]]];
        (p[0] - q[0]).hypot(p[1] - q[1])
    };
    let (a, b) = pairs
        .min_by(|p, q| distance(p).total_cmp(&distance(q)))
        .unwrap_or((0, 0));
    let around = (0..=hole.len()).map(|k| hole[(b + hole.len() - k % hole.len()) % hole.len()]);
    let mut ring = outline[..=a].to_vec();
    ring.extend(around);
    ring.extend(&outline[a..]);
    ring
}

struct Solid {
    vertices: Vec<[f64; 3]>,
    faces: Vec<[usize; 3]>,
}

impl Solid {
    /// All points at every level. Unused ones are dropped at the end.
    fn new(points: &[P2], levels: &[f64]) -> Self {
        let lift = |z: &f64| points.iter().map(|&[x, y]| [x, y, *z]).collect::<Vec<_>>();
        Self {
            vertices: levels.iter().flat_map(lift).collect(),
            faces: Vec::new(),
        }
    }

    /// A flat face that looks up or down.
    fn flat(&mut self, triangles: &[[usize; 3]], start: usize, up: bool) {
        self.faces.extend(triangles.iter().map(|&[a, b, c]| {
            let t = if up { [a, b, c] } else { [a, c, b] };
            t.map(|i| start + i)
        }));
    }

    /// Walls between two levels. The solid lies to the left of the ring.
    fn walls(&mut self, ring: &[usize], [low, high]: [usize; 2]) {
        for (k, &a) in ring.iter().enumerate() {
            let b = ring[(k + 1) % ring.len()];
            self.faces
                .extend([[low + a, low + b, high + b], [low + a, high + b, high + a]]);
        }
    }

    fn finish(self) -> Result<CollisionMesh, Box<dyn Error>> {
        let mut place = vec![usize::MAX; self.vertices.len()];
        let mut vertices = Vec::new();
        let mut faces = self.faces;
        for i in faces.iter_mut().flatten() {
            if place[*i] == usize::MAX {
                place[*i] = vertices.len();
                let [x, y, z] = self.vertices[*i];
                vertices.push([x - LOW[0], y - LOW[1], z - LOW[2]]);
            }
            *i = place[*i];
        }
        let policy = MeshPolicy::TwoSidedSurface;
        Ok(CollisionMesh::new(vertices, faces, policy)?)
    }
}

/// A block across the tank with a slot from the left, an eye above its end
/// and a spiral chamber that opens to the right.
fn casing() -> Result<CollisionMesh, Box<dyn Error>> {
    const SIDES: usize = 32;
    let mut points = Vec::<P2>::new();
    let mut add = |list: Vec<P2>| {
        let start = points.len();
        points.extend(list);
        (start..points.len()).collect::<Vec<_>>()
    };
    let arc = |radius: f64, from: f64, to: f64, n: usize| {
        (0..=n)
            .map(|k| {
                let (sin, cos) = (from + (to - from) * k as f64 / n as f64).sin_cos();
                [radius * cos, radius * sin]
            })
            .collect::<Vec<_>>()
    };
    let mut circle = arc(EYE_RADIUS, 0.02, 0.02 + TAU, SIDES);
    circle.pop();
    let eye = add(circle);
    // Counterclockwise around the opening, from the lower left corner.
    let mut outline = vec![[BLOCK[0], -SLOT_RADIUS]];
    outline.extend(arc(SLOT_RADIUS, -0.25 * TAU, 0.25 * TAU, SIDES / 2));
    outline.push([BLOCK[0], SLOT_RADIUS]);
    let slot = add(outline);
    // The spiral grows counterclockwise from the tongue and ends in a
    // straight outlet at the bottom, along the direction of the blades.
    let tongue = -0.09 * TAU;
    let end = 0.75 * TAU;
    let radius = |angle: f64| SPIRAL[0] + SPIRAL[1] * (angle - tongue) / TAU;
    let mut outline = (0..=2 * SIDES)
        .map(|k| {
            let angle = tongue + (end - tongue) * k as f64 / (2 * SIDES) as f64;
            let (sin, cos) = angle.sin_cos();
            [radius(angle) * cos, radius(angle) * sin]
        })
        .collect::<Vec<_>>();
    let [start, bottom] = [outline[0], outline[outline.len() - 1]];
    outline.push([BLOCK[1], bottom[1]]);
    outline.push([BLOCK[1], start[1]]);
    let spiral = add(outline);
    let sides = [LOW[1] - BEYOND, HIGH[1] + BEYOND];
    let corners = add(vec![
        [BLOCK[0], sides[0]],
        [BLOCK[1], sides[0]],
        [BLOCK[1], sides[1]],
        [BLOCK[0], sides[1]],
    ]);
    // Corners of both openings also divide the edges of the full block.
    let [slot_low, slot_high] = [slot[0], slot[slot.len() - 1]];
    let [out_low, out_high] = [spiral[spiral.len() - 2], spiral[spiral.len() - 1]];
    let [a, b, c, d] = [corners[0], corners[1], corners[2], corners[3]];
    let full = vec![a, b, out_low, out_high, c, d, slot_high, slot_low];
    // Clockwise along an opening, so that the solid stays to the left.
    let mut around_slot = vec![a, b, out_low, out_high, c, d];
    around_slot.extend(slot.iter().rev());
    let mut around_spiral = vec![a, b, out_low];
    around_spiral.extend(spiral[..spiral.len() - 2].iter().rev());
    around_spiral.extend([out_high, c, d, slot_high, slot_low]);
    let n = points.len();
    let levels = [LOW[2] - BEYOND, LEVELS[0], LEVELS[1], HIGH[2] + BEYOND];
    let mut solid = Solid::new(&points, &levels);
    solid.flat(&triangulate(&points, around_slot.clone())?, 0, false);
    let ceiling = triangulate(&points, with_hole(&points, &slot, &eye))?;
    solid.flat(&ceiling, n, false);
    let floor = triangulate(&points, with_hole(&points, &spiral, &eye))?;
    solid.flat(&floor, 2 * n, true);
    solid.flat(&triangulate(&points, around_spiral.clone())?, 3 * n, true);
    solid.walls(&around_slot, [0, n]);
    solid.walls(&full, [n, 2 * n]);
    solid.walls(&eye.into_iter().rev().collect::<Vec<_>>(), [n, 2 * n]);
    solid.walls(&around_spiral, [2 * n, 3 * n]);
    solid.finish()
}

/// Straight blades below a disc on a shaft that leaves through the lid.
fn wheel() -> Result<CollisionMesh, Box<dyn Error>> {
    const ARC: usize = 6;
    let mut points = Vec::<P2>::new();
    let half = 0.5 * BLADE_THICKNESS;
    let mut rim = Vec::new();
    let mut blades = Vec::new();
    let tip = (WHEEL_RADIUS.powi(2) - half * half).sqrt();
    let start = (half / WHEEL_RADIUS).asin();
    let pitch = TAU / BLADES as f64;
    for blade in 0..BLADES {
        let turn = 0.13 + pitch * blade as f64;
        let (sin, cos) = turn.sin_cos();
        let first = points.len();
        for [r, w] in [
            [BLADE_INNER_RADIUS, half],
            [BLADE_INNER_RADIUS, -half],
            [tip, -half],
            [tip, half],
        ] {
            points.push([r * cos - w * sin, r * sin + w * cos]);
        }
        blades.push([first, first + 1, first + 2, first + 3]);
        rim.extend([first + 2, first + 3]);
        for k in 1..=ARC {
            let along = start + (pitch - 2. * start) * k as f64 / (ARC + 1) as f64;
            let (sin, cos) = (turn + along).sin_cos();
            rim.push(points.len());
            points.push([WHEEL_RADIUS * cos, WHEEL_RADIUS * sin]);
        }
    }
    let shaft = (0..24)
        .map(|k| {
            let (sin, cos) = (TAU * k as f64 / 24.).sin_cos();
            points.push([SHAFT_RADIUS * cos, SHAFT_RADIUS * sin]);
            points.len() - 1
        })
        .collect::<Vec<_>>();
    // The underside of the disc is the area that the blades leave free.
    let mut free = Vec::new();
    for (k, &[a, b, c, d]) in blades.iter().enumerate() {
        free.extend([c, b, a, d]);
        free.extend((0..ARC).map(|s| rim[k * (ARC + 2) + 2 + s]));
    }
    let n = points.len();
    let top = WHEEL[1] - DISC;
    let mut solid = Solid::new(&points, &[WHEEL[0], top, WHEEL[1], HIGH[2] + BEYOND]);
    for &blade in &blades {
        solid.flat(&triangulate(&points, blade.to_vec())?, 0, false);
        solid.walls(&blade, [0, n]);
    }
    solid.flat(&triangulate(&points, free)?, n, false);
    solid.walls(&rim, [n, 2 * n]);
    let cover = triangulate(&points, with_hole(&points, &rim, &shaft))?;
    solid.flat(&cover, 2 * n, true);
    solid.walls(&shaft, [2 * n, 3 * n]);
    solid.flat(&triangulate(&points, shaft)?, 3 * n, true);
    solid.finish()
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let (args, backend) = match args.as_slice() {
        [args @ .., last] if last == "cuda" => (args, PressureBackend::CudaMultigrid),
        args => (args, PressureBackend::Multigrid),
    };
    let [cells, flow, turns] = args else {
        return Err("expected cells per wheel diameter, flow in l/s, turns and [cuda]".into());
    };
    let n = cells.parse::<u32>()?;
    let (flow, turns) = (1e-3 * flow.parse::<f64>()?, turns.parse::<f64>()?);
    if !((48..=160).contains(&n) && n.is_multiple_of(8))
        || !(0. ..=5e-3).contains(&flow)
        || !(turns > 0. && turns <= 50.)
    {
        return Err(
            "choose 48 to 160 cells (a multiple of 8), 0 to 5 l/s and up to 50 turns".into(),
        );
    }
    let h = 2. * WHEEL_RADIUS / f64::from(n);
    let size: [f64; 3] = std::array::from_fn(|d| HIGH[d] - LOW[d]);
    let counts = size.map(|length| (length / h).round() as u64);
    let grid = GridGeometry::new(counts, [h; 3], [0.; 3])?;
    let (casing, wheel) = (casing()?, wheel()?);
    let water = MaterialPair::water_air().liquid();
    let density = water.density();
    let inflow = Inflow {
        liquid_fraction: 1.,
        temperature_kelvin: 293.15,
    };
    let mut physics = VoxelMaterialPhysics::default();
    let inlet_speed = flow / (size[1] * size[2]);
    physics.open_boundaries.0[0] = [
        Some(OpenFace::VelocityInlet {
            speed_m_s: inlet_speed,
            inflow,
        }),
        Some(OpenFace::Pressure {
            pressure_pa: 0.,
            inflow,
        }),
    ];
    let mut tank = MovingCutTank::new_with_crossing_bodies(
        grid.clone(),
        MaterialPair::new(water, water),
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
            meshes: &[&casing, &wheel],
            crossed: [[false; 2], [true; 2], [true; 2]],
        },
    )?;
    tank.set_momentum_transport(MomentumTransport::LimitedLinear)?;
    let omega = TAU * TURNS_PER_SECOND;
    let still = RigidWallVelocity {
        translation_m_s: [0.; 3],
        angular_velocity_rad_s: [0.; 3],
        pivot_m: [-LOW[0], -LOW[1], 0.],
    };
    let turning = RigidWallVelocity {
        angular_velocity_rad_s: [0., 0., omega],
        ..still
    };
    println!(
        "turns,dt,retries,head_m,torque_n_m,friction_torque_n_m,shaft_w,hydraulic_w,iterations"
    );
    let start = Instant::now();
    let end = turns / TURNS_PER_SECOND;
    let [nx, ny, nz] = grid.counts();
    // One step may turn the blade tips by 0.35 voxels.
    let longest = 0.35 * h / (omega * WHEEL_RADIUS);
    let mut request = longest;
    let mut steps = 0;
    let mut samples = Vec::new();
    while end - tank.state().time() > 1e-9 * end {
        let limit = request.min(end - tank.state().time());
        let motion = |body: usize, _| if body == 0 { still } else { turning };
        let r = tank.step_bodies_up_to(limit, motion, |_| false)?;
        request = r.next_dt(longest);
        steps += 1;
        let pressure = tank.state().pressure().ok_or("no pressure")?;
        let inlet = (0..ny * nz).map(|k| pressure[k * nx]).sum::<f64>() / (ny * nz) as f64;
        let load = tank.body_loads()[1];
        let torque = -load.total().torque_n_m[2];
        // Between the open water at both ends, so the outlet jet is lost.
        let rise = -inlet - 0.5 * density * inlet_speed.powi(2);
        let sample = [r.dt, rise / (density * GRAVITY), torque];
        samples.push((r.time, sample));
        println!(
            "{:.5},{:.3e},{},{:.4},{:.5},{:.5},{:.3},{:.3},{}",
            r.time * TURNS_PER_SECOND,
            r.dt,
            r.retries,
            sample[1],
            torque,
            -load.viscosity.torque_n_m[2],
            torque * omega,
            flow * rise,
            r.projection.pressure.iterations
        );
    }
    let elapsed = start.elapsed().as_secs_f64();
    eprintln!(
        "{steps} steps in {elapsed:.1} s, {:.2} million cell steps/s",
        steps as f64 * grid.cell_len() as f64 / elapsed / 1e6
    );
    // Average of the last turn.
    let from = end - 1. / TURNS_PER_SECOND;
    let last = samples.iter().filter(|s| s.0 > from + 1e-12);
    let mut sum = [0.; 3];
    for (_, [dt, head, torque]) in last {
        sum[0] += dt;
        sum[1] += dt * head;
        sum[2] += dt * torque;
    }
    let [head, torque] = [sum[1] / sum[0], sum[2] / sum[0]];
    let tip = omega * WHEEL_RADIUS;
    eprintln!(
        "flow {:.2} l/s, head {head:.3} m ({:.3} of the tip speed squared), shaft {:.2} W, efficiency {:.3}",
        1e3 * flow,
        GRAVITY * head / tip.powi(2),
        torque * omega,
        flow * density * GRAVITY * head / (torque * omega)
    );
    Ok(())
}
