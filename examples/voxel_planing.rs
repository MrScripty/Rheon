//! A flat plate that planes on water, like a water ski.
//! Run with `cargo run --release --features parallel --example voxel_planing -- 24 12 0.8 4 12`.
use rheon::{
    Axis, CollisionMesh, MeshPolicy, PressureSettings,
    voxel_material::{
        CrossingBodies, Inflow, MaterialPair, MaterialProperties, MomentumTransport, MovingCutTank,
        OpenFace, PressureBackend, RigidWallVelocity, StretchedGrid, VoxelMaterialConfig,
        VoxelMaterialPhysics,
    },
};
use std::{error::Error, time::Instant};

/// Width of the plate in m. All lengths below are in units of it.
const BEAM: f64 = 0.3;
const LENGTH: f64 = 2.4;
const THICKNESS: f64 = 0.2;
/// Equal voxels around the plate and the whole tank. The tank ends at the
/// middle of the plate. The trailing edge is at the origin of the stream axis,
/// and the still surface at a height of zero.
const CORE: [[f64; 2]; 3] = [[-2.75, 1.], [0., 0.75], [-0.75, 1.]];
const DOMAIN: [[f64; 2]; 3] = [[-6., 7.], [0., 5.], [-4., 3.]];
const GROWTH: f64 = 1.15;
const GRAVITY: f64 = 9.81;

/// The plate with its trailing edge at the depth `draft`.
fn plate(trim: f64, draft: f64) -> Result<CollisionMesh, Box<dyn Error>> {
    let (sin, cos) = trim.sin_cos();
    let front = [-LENGTH * cos, LENGTH * sin - draft];
    let profile = [
        [0., -draft],
        front,
        [front[0], front[1] + THICKNESS],
        [0., THICKNESS - draft],
    ];
    let mut vertices = Vec::new();
    for y in [-0.25, 0.5] {
        vertices.extend(profile.map(|[x, z]| [x * BEAM, y * BEAM, z * BEAM]));
    }
    // The profile runs clockwise as seen from the side at negative y.
    let mut faces = vec![[0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7]];
    for a in 0..4 {
        let b = (a + 1) % 4;
        faces.extend([[a, b, b + 4], [a, b + 4, a + 4]]);
    }
    Ok(CollisionMesh::new(
        vertices,
        faces,
        MeshPolicy::TwoSidedSurface,
    )?)
}

/// Lift of a planing flat plate over dynamic pressure and squared beam, after
/// Savitsky (1964). `wetted` is the mean wetted length in beams.
fn savitsky(trim_deg: f64, wetted: f64, speed_coefficient: f64) -> f64 {
    let buoyancy = 0.0055 * wetted.powf(2.5) / speed_coefficient.powi(2);
    trim_deg.powf(1.1) * (0.012 * wetted.sqrt() + buoyancy)
}

/// Distance of the force from the trailing edge over the wetted length, from
/// the same measurements.
fn savitsky_center(wetted: f64, speed_coefficient: f64) -> f64 {
    0.75 - 1. / (5.21 * (speed_coefficient / wetted).powi(2) + 2.39)
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let (args, backend) = match args.as_slice() {
        [args @ .., last] if last == "cuda" => (args, PressureBackend::CudaMultigrid),
        args => (args, PressureBackend::Multigrid),
    };
    let [cells, trim, submerged, coefficient, beams] = args else {
        return Err(
            "expected cells per beam, trim in degrees, length below the still surface in \
                    beams, speed over the root of gravity times beam, way in beams, [cuda]"
                .into(),
        );
    };
    let n = cells.parse::<u32>()?;
    let [trim_deg, submerged, coefficient, way] = [
        trim.parse::<f64>()?,
        submerged.parse::<f64>()?,
        coefficient.parse::<f64>()?,
        beams.parse::<f64>()?,
    ];
    if !(8..=96).contains(&n)
        || n % 4 != 0
        || !(4. ..=20.).contains(&trim_deg)
        || !(0.2..=1.8).contains(&submerged)
        || !(2. ..=10.).contains(&coefficient)
        || !(1. ..=100.).contains(&way)
    {
        return Err(
            "choose 8 to 96 cells (a multiple of 4), 4 to 20 degrees, 0.2 to 1.8 beams \
                    below the surface, a speed of 2 to 10 and 1 to 100 beams of way"
                .into(),
        );
    }
    let trim = trim_deg.to_radians();
    let draft = submerged * trim.sin();
    let speed = coefficient * (GRAVITY * BEAM).sqrt();
    let end = way * BEAM / speed;
    let h = BEAM / f64::from(n);
    let scale = |b: [[f64; 2]; 3]| b.map(|pair| pair.map(|x| x * BEAM));
    let grid = StretchedGrid::new(h, scale(CORE), scale(DOMAIN), GROWTH)?;
    let mesh = plate(trim, draft)?;
    let inflow = Inflow {
        liquid_fraction: 1.,
        temperature_kelvin: 293.15,
    };
    let mut physics = VoxelMaterialPhysics::default();
    physics.open_boundaries.0[0] = [
        Some(OpenFace::VelocityInlet {
            speed_m_s: speed,
            inflow,
        }),
        Some(OpenFace::Pressure {
            pressure_pa: 0.,
            inflow,
        }),
    ];
    let planes = grid.planes_m(Axis::Z);
    let counts = grid.counts();
    let initial = (0..grid.cell_len())
        .map(|i| {
            let k = i / (counts[0] * counts[1]);
            (-planes[k] / (planes[k + 1] - planes[k])).clamp(0., 1.)
        })
        .collect::<Vec<_>>();
    let water = MaterialProperties::new(998., 1.0e-3)?;
    let air = MaterialProperties::new(1.2, 1.8e-5)?;
    let mut tank = MovingCutTank::new_stretched(
        &grid,
        MaterialPair::new(water, air),
        &initial,
        VoxelMaterialConfig {
            gravity: [0., 0., -GRAVITY],
            pressure: PressureSettings::for_flow(speed, h),
            memory_limit: 12 << 30,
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
    let still = RigidWallVelocity::STATIONARY;
    tank.initialize_velocity(still, |axis, _| if axis == Axis::X { speed } else { 0. })?;
    eprintln!(
        "{counts:?} voxels, {speed:.3} m/s, trailing edge {:.4} m deep",
        draft * BEAM
    );
    println!("beams,dt,retries,lift,drag,friction_drag,center,wetted_middle,wetted_side");
    let start = Instant::now();
    let unit = 0.5 * 998. * speed * speed * BEAM * BEAM;
    let longest = 0.5 * h / speed;
    let mut request = 0.2 * longest;
    let mut samples = Vec::new();
    while end - tank.state().time() > 1e-9 * end {
        let limit = request.min(end - tank.state().time());
        let r = tank.step_up_to(limit, |_| still, |_| false)?;
        request = r.next_dt(longest);
        // Half of the plate lies in the tank.
        let load = tank.body_loads()[0];
        let total = load.total();
        let lift = 2. * total.force_n[2] / unit;
        let drag = 2. * total.force_n[0] / unit;
        let friction = 2. * load.viscosity.force_n[0] / unit;
        // The force acts in front of the trailing edge, in beams along the
        // plate.
        let center = total.torque_n_m[1] / total.force_n[0].hypot(total.force_n[2]) / BEAM;
        let wetted =
            [0.5 * h, 0.5 * BEAM - 2.5 * h].map(|y| stagnation(&tank, &grid, y, trim, draft));
        samples.push([
            r.time * speed / BEAM,
            r.dt,
            lift,
            drag,
            friction,
            center,
            wetted[0],
            wetted[1],
        ]);
        println!(
            "{:.4},{:.3e},{},{lift:.5},{drag:.5},{friction:.5},{center:.3},{:.3},{:.3}",
            r.time * speed / BEAM,
            r.dt,
            r.retries,
            wetted[0],
            wetted[1]
        );
    }
    let elapsed = start.elapsed().as_secs_f64();
    let steps = samples.len();
    eprintln!(
        "{steps} steps in {elapsed:.1} s, {:.2} million cell steps/s",
        steps as f64 * grid.cell_len() as f64 / elapsed / 1e6
    );
    for [from, to] in [[0.5, 0.75], [0.75, 1.]] {
        let part = samples
            .iter()
            .filter(|s| (from * way..=to * way * (1. + 1e-9)).contains(&s[0]));
        let mut sum = [0.; 7];
        for s in part {
            sum[0] += s[1];
            for k in 0..6 {
                sum[k + 1] += s[1] * s[k + 2];
            }
        }
        let [lift, drag, friction, center, middle, side] =
            [1, 2, 3, 4, 5, 6].map(|k| sum[k] / sum[0]);
        let wetted = 0.5 * (middle + side);
        eprintln!(
            "{:.1} to {:.1} beams: lift {lift:.4} (Savitsky {:.4} for a wetted length of \
             {wetted:.3} beams), drag {drag:.4} (friction {friction:.4}, lift times slope {:.4}), \
             force {:.3} (Savitsky {:.3}) of the wetted length ahead of the trailing edge",
            from * way,
            to * way,
            savitsky(trim_deg, wetted, coefficient),
            lift * trim.tan(),
            center / wetted,
            savitsky_center(wetted, coefficient),
        );
    }
    Ok(())
}

/// Length in beams from the trailing edge to the highest pressure under the
/// plate at `y`, where the stream divides into the wake and the spray.
fn stagnation(tank: &MovingCutTank, grid: &StretchedGrid, y: f64, trim: f64, draft: f64) -> f64 {
    let state = tank.state();
    let Some(pressure) = state.pressure() else {
        return 0.;
    };
    let counts = grid.counts();
    let find = |axis: Axis, x: f64| {
        let planes = grid.planes_m(axis);
        planes.partition_point(|p| *p <= x).saturating_sub(1)
    };
    let j = find(Axis::Y, y);
    let water = state.liquid_fraction();
    let mut best = (0., 0.);
    for i in find(Axis::X, -LENGTH * BEAM * trim.cos())..find(Axis::X, 0.) {
        let planes = grid.planes_m(Axis::X);
        let x = 0.5 * (planes[i] + planes[i + 1]);
        let width = planes[i + 1] - planes[i];
        // One and a half voxels below the plate.
        let z = -x * trim.tan() - draft * BEAM - 1.5 * width;
        let k = find(Axis::Z, z);
        let cell = i + counts[0] * (j + counts[1] * k);
        // Leave out the weight of the water at rest.
        let excess = pressure[cell] + 998. * GRAVITY * z.min(0.);
        if excess > best.0 && water[cell] > 0.5 {
            best = (excess, -x / trim.cos());
        }
    }
    best.1 / BEAM
}
