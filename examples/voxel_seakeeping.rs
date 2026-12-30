//! Heave and pitch of a hull that sails against regular waves.
//! Run with `cargo run --release --features parallel --example voxel_seakeeping -- 60 0.3 1.25 0.006`.
use rheon::{
    Axis, CollisionMesh, MeshPolicy, PressureSettings,
    voxel_material::{
        CrossingBodies, ForceTorque, FreeBody, Inflow, MaterialPair, MaterialProperties,
        MomentumTransport, MovingCutTank, OpenFace, PressureBackend, RegularWave,
        RigidWallVelocity, Stream, StretchedGrid, VoxelMaterialConfig, VoxelMaterialPhysics,
        WaveSettings,
    },
};
use std::{
    error::Error,
    f64::consts::{PI, TAU},
    sync::Arc,
    time::Instant,
};

/// Length of the hull in m. The other lengths are in units of it. This is the
/// third Wigley hull that Journée tested in Delft in 1992.
const LENGTH: f64 = 3.;
const BEAM: f64 = 0.1;
const DRAFT: f64 = 0.0625;
const FREEBOARD: f64 = 0.075;
/// Height of the centre of mass over the surface at rest, and the radius of
/// gyration for pitch.
const CENTER: f64 = -0.0175 / 3.;
const GYRATION: f64 = 0.25;
/// Equal voxels from the inlet to a place behind the hull, and the whole tank.
/// The water runs along x with the waves, and the still surface is at a
/// height of zero. The tank ends at the middle of the hull.
const CORE: [[f64; 2]; 3] = [[-1.1, 0.65], [0., 0.12], [-DRAFT - RISE, FREEBOARD + RISE]];
const DOMAIN: [[f64; 2]; 3] = [[-1.1, 4.], [0., 2.], [-1.2, 0.5]];
/// The bow can move up and down by this much.
const RISE: f64 = 0.07;
const GROWTH: f64 = 1.12;
const GRAVITY: f64 = 9.81;
const VISCOSITY: f64 = 1.1e-6;
const DENSITY: f64 = 1000.;
/// The bow and the stern are edges in the middle plane. Move this plane by a
/// part of a voxel into the hull, so that no edge lies in a wall of the tank.
const INSET: f64 = 0.06;
/// Periods in which the hull meets the waves, in all and at the end that count.
const PERIODS: f64 = 12.;
const MEASURED: f64 = 4.;

/// Half of the breadth at `x` and the height `z`.
fn breadth(x: f64, z: f64) -> f64 {
    let depth = z.min(0.) / DRAFT;
    let along = 4. * x * x;
    0.5 * BEAM * (1. - along) * (1. + 0.2 * along) * (1. - depth * depth)
}

/// The hull with vertical sides above the water at rest.
fn hull(shift: f64) -> Result<CollisionMesh, Box<dyn Error>> {
    const ALONG: usize = 48;
    const BELOW: usize = 12;
    let heights = (0..=BELOW)
        .map(|k| -DRAFT * (0.5 * PI * k as f64 / BELOW as f64).cos())
        .map(|z| if z.abs() < 1e-12 { 0. } else { z })
        .chain([FREEBOARD])
        .collect::<Vec<_>>();
    let mut vertices = Vec::new();
    // Both sides share the keel, the bow and the stern.
    let mut sides = [const { Vec::new() }; 2];
    for (k, &z) in heights.iter().enumerate() {
        for i in 0..=ALONG {
            let x = i as f64 / ALONG as f64 - 0.5;
            let y = breadth(x, z);
            let edge = k == 0 || i == 0 || i == ALONG;
            for (side, sign) in [1., -1.].into_iter().enumerate() {
                if side == 0 || !edge {
                    vertices.push([x, if edge { 0. } else { sign * y }, z]);
                }
                sides[side].push(vertices.len() - 1);
            }
        }
    }
    let row = ALONG + 1;
    let mut faces = Vec::new();
    for (side, at) in sides.iter().enumerate() {
        for k in 0..heights.len() - 1 {
            for i in 0..ALONG {
                let [a, b] = [at[k * row + i], at[k * row + i + 1]];
                let [c, d] = [at[(k + 1) * row + i], at[(k + 1) * row + i + 1]];
                // The diagonals of the front mirror those of the back, so no
                // triangle lies flat between both sides.
                let halves = if 2 * i < ALONG {
                    [[a, c, d], [a, d, b]]
                } else {
                    [[a, c, b], [b, c, d]]
                };
                for [p, q, r] in halves {
                    faces.push(if side == 0 { [p, q, r] } else { [p, r, q] });
                }
            }
        }
    }
    let deck = (heights.len() - 1) * row;
    for i in 0..ALONG {
        let [a, b] = [sides[0][deck + i], sides[0][deck + i + 1]];
        let [c, d] = [sides[1][deck + i], sides[1][deck + i + 1]];
        if a != c {
            faces.push([a, c, b]);
        }
        if b != d {
            faces.push([b, c, d]);
        }
    }
    for v in &mut vertices {
        v[1] -= shift;
        *v = v.map(|x| x * LENGTH);
    }
    let policy = MeshPolicy::TwoSidedSurface;
    Ok(CollisionMesh::new(vertices, faces, policy)?)
}

/// Mass of the water in kg that the hull displaces at rest on one side of a
/// plane at the distance `shift` from its middle.
fn displacement(mesh: &CollisionMesh, shift: f64) -> f64 {
    // Sum the prisms between the wet triangles and the surface at rest. The
    // mesh has both sides.
    let vertices = mesh.vertices();
    let prisms = mesh.triangles().iter().map(|t| {
        let [a, b, c] = t.map(|i| vertices[i]);
        let area = 0.5 * ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]));
        area * [a, b, c].map(|p| p[2].min(0.)).iter().sum::<f64>() / 3.
    });
    let whole = 0.5 * prisms.sum::<f64>().abs();
    let side = |shift: f64| {
        const PARTS: u32 = 400;
        let at = |i: u32| (f64::from(i) + 0.5) / f64::from(PARTS);
        let widths = (0..PARTS * PARTS).map(|i| {
            let (x, z) = (at(i % PARTS) - 0.5, -DRAFT * at(i / PARTS));
            (breadth(x, z) - shift).max(0.)
        });
        widths.sum::<f64>()
    };
    DENSITY * whole * side(shift) / side(0.)
}

/// Mean of the values over whole periods and the part a cos(wt + b) that
/// swings with the waves, as a and b in degrees. Each row holds the time, the
/// duration of its step and the values.
fn swing(rows: &[[f64; 5]], column: usize, omega: f64, from: f64) -> [f64; 3] {
    let mut sums = [0.; 4];
    for row in rows {
        let part = row[0] - (row[0] - row[1]).max(from);
        if part > 0. {
            let (sin, cos) = (omega * row[0]).sin_cos();
            for (sum, wave) in sums.iter_mut().zip([1., 2. * cos, -2. * sin]) {
                *sum += part * wave * row[column];
            }
            sums[3] += part;
        }
    }
    let [mean, cos, sin] = [0, 1, 2].map(|i| sums[i] / sums[3]);
    [
        mean,
        cos.hypot(sin),
        sin.atan2(cos).to_degrees().rem_euclid(360.),
    ]
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let (args, backend) = match args.as_slice() {
        [args @ .., last] if last == "cuda" => (args, PressureBackend::CudaMultigrid),
        args => (args, PressureBackend::Multigrid),
    };
    let [cells, froude, waves, amplitude] = args else {
        return Err(
            "expected cells per length, Froude number, length and amplitude of the waves in hull lengths, [cuda]".into(),
        );
    };
    let n = cells.parse::<u32>()?;
    let [froude, waves, amplitude] = [
        froude.parse::<f64>()?,
        waves.parse::<f64>()?,
        amplitude.parse::<f64>()?,
    ];
    if !(50..=400).contains(&n)
        || !(0.1..=0.5).contains(&froude)
        || !(0.5..=3.).contains(&waves)
        || !(0.001..=0.02).contains(&amplitude)
    {
        return Err("choose 50 to 400 cells, a Froude number of 0.1 to 0.5, waves of 0.5 to 3 lengths and an amplitude of 0.001 to 0.02".into());
    }
    let speed = froude * (GRAVITY * LENGTH).sqrt();
    let h = LENGTH / f64::from(n);
    let scale = |b: [[f64; 2]; 3]| b.map(|pair| pair.map(|x| x * LENGTH));
    // Round the core outwards to whole voxels, and the inlet with it.
    let whole = |x: f64, up: bool| {
        let x = x * f64::from(n);
        (if up {
            (x - 1e-9).ceil()
        } else {
            (x + 1e-9).floor()
        }) / f64::from(n)
    };
    let mut core = CORE.map(|[a, b]| [whole(a, false), whole(b, true)]);
    // The hull keeps a distance to wider voxels.
    core[2][0] -= 4. / f64::from(n);
    core[2][1] += 4. / f64::from(n);
    let mut domain = DOMAIN;
    domain[0][0] = core[0][0];
    let grid = StretchedGrid::new(h, scale(core), scale(domain), GROWTH)?;
    let inset = INSET / f64::from(n);
    let mesh = hull(inset)?;
    let gravity = [0., 0., -GRAVITY];
    // The hull meets the waves with a higher frequency than a fixed point.
    let k = TAU / (waves * LENGTH);
    let depth = -domain[2][0] * LENGTH;
    let omega = (GRAVITY * k * (k * depth).tanh()).sqrt() + k * speed;
    let period = TAU / omega;
    let wave = Arc::new(RegularWave::new(WaveSettings {
        height_m: 2. * amplitude * LENGTH,
        period_s: period,
        depth_m: depth,
        level_m: 0.,
        gravity_m_s2: gravity,
        direction: (Axis::X, true),
        current_m_s: speed,
    })?);
    let planes = [Axis::X, Axis::Y, Axis::Z].map(|a| grid.planes_m(a));
    let middle = |d: usize, i: usize| 0.5 * planes[d][i] + 0.5 * planes[d][i + 1];
    let counts = grid.counts();
    let initial = (0..grid.cell_len())
        .map(|i| {
            let k = i / (counts[0] * counts[1]);
            let level = wave.level_m(0., [middle(0, i % counts[0]), 0., 0.]);
            let [low, high] = [planes[2][k], planes[2][k + 1]];
            ((level - low) / (high - low)).clamp(0., 1.)
        })
        .collect::<Vec<_>>();
    let inflow = Inflow {
        liquid_fraction: 0.,
        temperature_kelvin: 293.15,
    };
    let open = Some(OpenFace::Pressure {
        pressure_pa: 0.,
        inflow,
    });
    let mut physics = VoxelMaterialPhysics::default();
    let inlet = OpenFace::VelocityInlet {
        speed_m_s: speed,
        inflow,
    };
    physics.open_boundaries.0[0] = [Some(inlet), open];
    physics.open_boundaries.0[2][1] = open;
    let water = MaterialProperties::new(DENSITY, VISCOSITY * DENSITY)?;
    let air = MaterialProperties::new(1.2, 1.8e-5)?;
    let mut tank = MovingCutTank::new_stretched(
        &grid,
        MaterialPair::new(water, air),
        &initial,
        VoxelMaterialConfig {
            gravity,
            pressure: PressureSettings::for_flow(speed, h),
            memory_limit: 24 << 30,
        },
        physics,
        backend,
        CrossingBodies {
            meshes: &[&mesh],
            crossed: [[false; 2], [true, false], [false; 2]],
        },
    )?;
    tank.set_momentum_transport(MomentumTransport::LimitedLinear)?;
    tank.enable_large_eddies(0.5)?;
    tank.set_outside_level(Some(0.))?;
    tank.set_stream(Axis::X, false, wave.clone())?;
    tank.initialize_velocity(RigidWallVelocity::STATIONARY, |axis, p| {
        let d = axis as usize;
        let point = std::array::from_fn(|c| {
            if c == d {
                planes[c][p[c]]
            } else {
                middle(c, p[c])
            }
        });
        wave.velocity_m_s(0., point)[d]
    })?;
    // Only one half of the hull lies in the tank and carries its mass there.
    // The tow rope keeps the hull in place along the stream.
    let mass = displacement(&mesh, inset);
    let turning = mass * (GYRATION * LENGTH).powi(2);
    let mut bodies = [Some(FreeBody {
        mass_kg: mass,
        center_m: [0., 0., CENTER * LENGTH],
        inertia_kg_m2: [[turning, 0., 0.], [0., turning, 0.], [0., 0., turning]],
        velocity_m_s: [0.; 3],
        angular_velocity_rad_s: [0.; 3],
        free_translation: [false, false, true],
        free_rotation: [false, true, false],
    })];
    eprintln!(
        "{counts:?} voxels, {speed:.3} m/s, waves of {:.3} m every {period:.4} s, half of the mass {mass:.2} kg",
        wave.length_m()
    );
    println!("periods,dt,retries,iterations,heave_m,pitch_deg,drag_n");
    let start = Instant::now();
    let longest = (0.5 * h / speed).min(period / 150.);
    let end = PERIODS * period;
    let mut request = 0.2 * longest;
    let mut pitch = 0.;
    let mut rows = Vec::new();
    while end - tank.state().time() > 1e-9 * end {
        // The pose turns with the speed at the start of the step. The bow
        // points against x, so it sinks with a negative angle about y.
        let turning = bodies[0].map_or(0., |b| b.angular_velocity_rad_s[1]);
        let r = tank.step_free_bodies_up_to(
            request.min(end - tank.state().time()),
            &mut bodies,
            |_, _| RigidWallVelocity::STATIONARY,
            |_, _, _| ForceTorque::default(),
            |_| false,
        )?;
        request = r.next_dt(longest);
        pitch -= r.dt * turning;
        let heave = bodies[0].map_or(0., |b| b.center_m[2]) - CENTER * LENGTH;
        let drag = 2. * tank.body_loads()[0].total().force_n[0];
        rows.push([r.time, r.dt, heave, pitch, drag]);
        println!(
            "{:.4},{:.3e},{},{},{heave:.6},{:.4},{drag:.3}",
            r.time / period,
            r.dt,
            r.retries,
            r.projection.pressure.iterations,
            pitch.to_degrees()
        );
    }
    let elapsed = start.elapsed().as_secs_f64();
    eprintln!(
        "{} steps in {elapsed:.1} s, {:.2} million cell steps/s",
        rows.len(),
        rows.len() as f64 * grid.cell_len() as f64 / elapsed / 1e6
    );
    for [from, to] in [[2. * MEASURED, MEASURED], [MEASURED, 0.]] {
        let rows = rows
            .iter()
            .copied()
            .filter(|r| r[0] < end - (to - 1e-6) * period);
        let rows = rows.collect::<Vec<_>>();
        let [heave, pitch, drag] = [2, 3, 4].map(|c| swing(&rows, c, omega, end - from * period));
        // Heave over the amplitude and pitch over the slope of the waves.
        let wave = amplitude * LENGTH;
        eprintln!(
            "periods {:.0} to {:.0}: heave {:.3} at {:.0} degrees, pitch {:.3} at {:.0} degrees, sinkage {:.2} mm, trim {:.3} degrees, drag {:.2} N",
            PERIODS - from,
            PERIODS - to,
            heave[1] / wave,
            heave[2],
            pitch[1] * LENGTH / (TAU * wave),
            pitch[2],
            -1e3 * heave[0],
            pitch[0].to_degrees(),
            drag[0]
        );
    }
    Ok(())
}
