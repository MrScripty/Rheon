//! Drag of a Wigley hull held fixed in a stream with waves, as in a towing tank.
//! Run with `cargo run --release --features parallel --example voxel_ship -- 100 0.316 10`.
use rheon::{
    Axis, CollisionMesh, MeshPolicy, PressureSettings,
    voxel_material::{
        CrossingBodies, Inflow, MaterialPair, MaterialProperties, MomentumTransport, MovingCutTank,
        OpenFace, PressureBackend, RigidWallVelocity, StretchedGrid, VoxelMaterialConfig,
        VoxelMaterialPhysics,
    },
};
use std::{error::Error, f64::consts::PI, time::Instant};

/// Length in m. All lengths below are in units of it.
const LENGTH: f64 = 4.;
const BEAM: f64 = 0.1;
const DRAFT: f64 = 0.0625;
const FREEBOARD: f64 = 0.04;
/// Equal voxels around the hull and the whole tank. The stream runs along x,
/// and the still surface is at a height of zero. The tank ends at the middle
/// of the hull.
const CORE: [[f64; 2]; 3] = [[-0.6, 0.65], [0., 0.12], [-0.13, 0.11]];
const DOMAIN: [[f64; 2]; 3] = [[-1.6, 3.], [0., 2.], [-1.5, 0.4]];
const GROWTH: f64 = 1.12;
const GRAVITY: f64 = 9.81;
/// Water at 15.6 °C. The measurements had Reynolds numbers of 5.57e6 and
/// 7.04e6 at Froude numbers of 0.25 and 0.316.
const VISCOSITY: f64 = 1.125e-6;
const DENSITY: f64 = 999.;
/// The bow and the stern are edges in the middle plane. Move this plane by a
/// part of a voxel into the hull, so that no edge lies in a wall of the tank.
const INSET: f64 = 0.06;

/// Half of the breadth at `x` and the height `z`.
fn breadth(x: f64, z: f64) -> f64 {
    let depth = z.min(0.) / DRAFT;
    0.5 * BEAM * (1. - 4. * x * x) * (1. - depth * depth)
}

/// The hull with vertical sides above the water, and its wetted surface at
/// rest in squared lengths.
fn hull(shift: f64) -> Result<(CollisionMesh, f64), Box<dyn Error>> {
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
    let mut wetted = 0.;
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
                    if k < BELOW {
                        wetted += area([p, q, r].map(|v| vertices[v]));
                    }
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
    let mesh = CollisionMesh::new(vertices, faces, MeshPolicy::TwoSidedSurface)?;
    Ok((mesh, wetted))
}

fn area([a, b, c]: [[f64; 3]; 3]) -> f64 {
    let [u, v] = [b, c].map(|p| [p[0] - a[0], p[1] - a[1], p[2] - a[2]]);
    let cross = [
        u[1] * v[2] - u[2] * v[1],
        u[2] * v[0] - u[0] * v[2],
        u[0] * v[1] - u[1] * v[0],
    ];
    0.5 * cross.iter().map(|x| x * x).sum::<f64>().sqrt()
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let (args, backend) = match args.as_slice() {
        [args @ .., last] if last == "cuda" => (args, PressureBackend::CudaMultigrid),
        args => (args, PressureBackend::Multigrid),
    };
    let [cells, froude, lengths] = args else {
        return Err("expected cells per length, Froude number, way in lengths, [cuda]".into());
    };
    let n = cells.parse::<u32>()?;
    let [froude, way] = [froude.parse::<f64>()?, lengths.parse::<f64>()?];
    if !(50..=400).contains(&n) || !(0.1..=0.6).contains(&froude) || !(1. ..=100.).contains(&way) {
        return Err(
            "choose 50 to 400 cells, a Froude number of 0.1 to 0.6 and 1 to 100 lengths".into(),
        );
    }
    let speed = froude * (GRAVITY * LENGTH).sqrt();
    let end = way * LENGTH / speed;
    let h = LENGTH / f64::from(n);
    let scale = |b: [[f64; 2]; 3]| b.map(|pair| pair.map(|x| x * LENGTH));
    // Round the core outwards to whole voxels.
    let whole = |x: f64, up: bool| {
        let x = x * f64::from(n);
        (if up {
            (x - 1e-9).ceil()
        } else {
            (x + 1e-9).floor()
        }) / f64::from(n)
    };
    let core = CORE.map(|[a, b]| [whole(a, false), whole(b, true)]);
    let grid = StretchedGrid::new(h, scale(core), scale(DOMAIN), GROWTH)?;
    let (mesh, wetted) = hull(INSET / f64::from(n))?;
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
    let water = MaterialProperties::new(DENSITY, VISCOSITY * DENSITY)?;
    let air = MaterialProperties::new(1.2, 1.8e-5)?;
    let mut tank = MovingCutTank::new_stretched(
        &grid,
        MaterialPair::new(water, air),
        &initial,
        VoxelMaterialConfig {
            gravity: [0., 0., -GRAVITY],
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
    let still = RigidWallVelocity::STATIONARY;
    tank.initialize_velocity(still, |axis, _| if axis == Axis::X { speed } else { 0. })?;
    eprintln!(
        "{counts:?} voxels, {speed:.3} m/s, Reynolds number {:.3e}, wetted surface {wetted:.4}",
        speed * LENGTH / VISCOSITY
    );
    println!("lengths,dt,retries,iterations,drag,friction,lift");
    let start = Instant::now();
    let unit = 0.5 * DENSITY * speed * speed * LENGTH * LENGTH * wetted;
    let longest = 0.5 * h / speed;
    let mut request = 0.2 * longest;
    let mut samples = Vec::new();
    while end - tank.state().time() > 1e-9 * end {
        let limit = request.min(end - tank.state().time());
        let r = tank.step_up_to(limit, |_| still, |_| false)?;
        request = r.next_dt(longest);
        // Half of the hull lies in the tank.
        let load = tank.body_loads()[0];
        let [drag, friction] =
            [load.total(), load.viscosity].map(|load| 2. * load.force_n[0] / unit);
        let lift = 2. * load.total().force_n[2] / unit;
        samples.push([r.time * speed / LENGTH, r.dt, drag, friction]);
        println!(
            "{:.4},{:.3e},{},{},{drag:.6},{friction:.6},{lift:.4}",
            r.time * speed / LENGTH,
            r.dt,
            r.retries,
            r.projection.pressure.iterations
        );
    }
    let elapsed = start.elapsed().as_secs_f64();
    let steps = samples.len();
    eprintln!(
        "{steps} steps in {elapsed:.1} s, {:.2} million cell steps/s",
        steps as f64 * grid.cell_len() as f64 / elapsed / 1e6
    );
    // The start leaves waves that beat with this period and fade slowly.
    let period = 8. * PI * froude * froude;
    for periods in [2., 1.] {
        let [from, to] = [way - periods * period, way - (periods - 1.) * period];
        if from < 0. {
            continue;
        }
        let part = samples.iter().filter(|s| s[0] > from && s[0] <= to + 1e-9);
        let sum = part.fold([0.; 3], |a, s| {
            [a[0] + s[1], a[1] + s[1] * s[2], a[2] + s[1] * s[3]]
        });
        let [drag, friction] = [1, 2].map(|k| sum[k] / sum[0]);
        eprintln!(
            "{from:.1} to {to:.1} lengths: drag {drag:.5} (friction {friction:.5}, pressure {:.5})",
            drag - friction
        );
    }
    Ok(())
}
