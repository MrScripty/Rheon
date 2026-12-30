//! Drag of a deeply submerged submarine hull in turbulent flow.
//! Run with `cargo run --release --features parallel --example voxel_submarine -- 24 1.2e7 24`.
use rheon::{
    CollisionMesh, MeshPolicy, PressureSettings,
    voxel_material::{
        CrossingBodies, Inflow, MaterialPair, MaterialProperties, MomentumTransport, MovingCutTank,
        OpenFace, PressureBackend, RigidWallVelocity, StretchedGrid, VoxelMaterialConfig,
        VoxelMaterialPhysics,
    },
};
use std::{
    error::Error,
    f64::consts::{PI, TAU},
    time::Instant,
};

/// In diameters of the hull. Speed and density are 1. The bow is half of an
/// ellipsoid and the stern a parabola, with a cylinder between them.
const LENGTH: f64 = 8.;
const BOW: f64 = 1.2;
const STERN: f64 = 3.;

/// Water around the hull. Two planes through its axis are mirrors, so a
/// quarter of the flow is enough.
const DOMAIN: [[f64; 2]; 3] = [[-8., 20.], [0., 6.], [0., 6.]];
/// Equal voxels surround the hull.
const CORE: [[f64; 2]; 3] = [[-0.5, 8.5], [0., 1.], [0., 1.]];
/// Ratio between the widths of neighboring layers outside of the core.
const GROWTH: f64 = 1.15;

fn radius(x: f64) -> f64 {
    let stern = x - (LENGTH - STERN);
    if x < BOW {
        0.5 * (1. - (1. - x / BOW).powi(2)).max(0.).sqrt()
    } else if stern > 0. {
        0.5 * (1. - (stern / STERN).powi(2))
    } else {
        0.5
    }
}

/// The whole hull, with its bow at the origin and its axis along X, and its
/// surface area.
fn hull(rings: usize, sides: usize) -> Result<(CollisionMesh, f64), Box<dyn Error>> {
    // Short panels at both ends of the bow and the stern.
    let part = |from: f64, length: f64, count: usize| {
        (0..count).map(move |i| {
            let t = 0.5 * (1. - (PI * i as f64 / count as f64).cos());
            from + length * t
        })
    };
    let middle = LENGTH - BOW - STERN;
    let stations = part(0., BOW, rings)
        .chain(part(BOW, middle, rings / 2))
        .chain(part(LENGTH - STERN, STERN, rings))
        .skip(1)
        .collect::<Vec<_>>();
    let mut vertices = vec![[0.; 3], [LENGTH, 0., 0.]];
    for &x in &stations {
        for s in 0..sides {
            let (sin, cos) = (TAU * (s as f64 + 0.5) / sides as f64).sin_cos();
            vertices.push([x, radius(x) * cos, radius(x) * sin]);
        }
    }
    let at = |ring: usize, s: usize| 2 + ring * sides + s % sides;
    let mut faces = Vec::new();
    for s in 0..sides {
        faces.push([0, at(0, s + 1), at(0, s)]);
        let last = stations.len() - 1;
        faces.push([1, at(last, s), at(last, s + 1)]);
        for ring in 0..last {
            let [a, b] = [at(ring, s), at(ring, s + 1)];
            let [c, d] = [at(ring + 1, s + 1), at(ring + 1, s)];
            faces.extend([[a, b, c], [a, c, d]]);
        }
    }
    let area = faces.iter().map(|face| {
        let [a, b, c] = face.map(|i| vertices[i]);
        let [u, v] = [b, c].map(|p| [0, 1, 2].map(|d| p[d] - a[d]));
        let cross = |i: usize, j: usize| u[i] * v[j] - u[j] * v[i];
        0.5 * cross(1, 2).hypot(cross(2, 0)).hypot(cross(0, 1))
    });
    let area = area.sum();
    let policy = MeshPolicy::TwoSidedSurface;
    Ok((CollisionMesh::new(vertices, faces, policy)?, area))
}

/// Usual estimate of the drag over the dynamic pressure and the surface:
/// friction of a flat plate (ITTC 1957) and the form factor of Hoerner for
/// slender bodies.
fn estimate(reynolds: f64) -> [f64; 2] {
    let plate = 0.075 / (reynolds.log10() - 2.).powi(2);
    let slender = 1. / LENGTH;
    let form = 1. + 1.5 * slender.powf(1.5) + 7. * slender.powi(3);
    [plate, plate * form]
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let (args, backend) = match args.as_slice() {
        [args @ .., last] if last == "cuda" => (args, PressureBackend::CudaMultigrid),
        args => (args, PressureBackend::Multigrid),
    };
    let (args, eddies) = match args {
        [args @ .., last] if last == "plain" => (args, false),
        args => (args, true),
    };
    let [cells, reynolds, seconds] = args else {
        return Err(
            "expected cells per diameter, Reynolds number of the length, seconds, [plain] and [cuda]"
                .into(),
        );
    };
    let n = cells.parse::<u32>()?;
    let reynolds = reynolds.parse::<f64>()?;
    let end = seconds.parse::<f64>()?;
    if !(12..=96).contains(&n)
        || n % 2 != 0
        || !(1e3..=1e10).contains(&reynolds)
        || !(1. ..=1000.).contains(&end)
    {
        return Err("choose an even 12 to 96 cells, Re 1e3 to 1e10 and 1 to 1000 s".into());
    }
    let h = 1. / f64::from(n);
    let grid = StretchedGrid::new(h, CORE, DOMAIN, GROWTH)?;
    let (mesh, surface) = hull(24, 64)?;
    let inflow = Inflow {
        liquid_fraction: 1.,
        temperature_kelvin: 293.15,
    };
    let mut physics = VoxelMaterialPhysics::default();
    physics.open_boundaries.0[0] = [
        Some(OpenFace::VelocityInlet {
            speed_m_s: 1.,
            inflow,
        }),
        Some(OpenFace::Pressure {
            pressure_pa: 0.,
            inflow,
        }),
    ];
    let water = MaterialProperties::new(1., LENGTH / reynolds)?;
    let mut tank = MovingCutTank::new_stretched(
        &grid,
        MaterialPair::new(water, water),
        &vec![1.; grid.cell_len()],
        VoxelMaterialConfig {
            gravity: [0.; 3],
            pressure: PressureSettings::for_flow(1., h),
            memory_limit: 12 << 30,
        },
        physics,
        backend,
        CrossingBodies {
            meshes: &[&mesh],
            crossed: [[false; 2], [true, false], [true, false]],
        },
    )?;
    tank.set_momentum_transport(MomentumTransport::LimitedLinear)?;
    if eddies {
        tank.enable_large_eddies(0.5)?;
    }
    eprintln!("{:?} voxels, surface {surface:.3}", grid.counts());
    println!("s,dt,retries,courant,drag,friction_drag,iterations");
    let start = Instant::now();
    let still = RigidWallVelocity {
        translation_m_s: [0.; 3],
        angular_velocity_rad_s: [0.; 3],
        pivot_m: [0.; 3],
    };
    let longest = 0.5 * h;
    let mut request = 0.2 * h;
    let mut samples = Vec::new();
    while end - tank.state().time() > 1e-9 * end {
        let limit = request.min(end - tank.state().time());
        let r = tank.step_up_to(limit, |_| still, |_| false)?;
        request = r.next_dt(longest);
        let load = tank.body_loads()[0];
        // A quarter of the hull lies in the tank.
        let unit = 0.5 * surface / 4.;
        let drag = load.total().force_n[0] / unit;
        let friction = load.viscosity.force_n[0] / unit;
        samples.push([r.time, r.dt, drag, friction]);
        println!(
            "{:.5},{:.3e},{},{:.3},{drag:.6},{friction:.6},{}",
            r.time, r.dt, r.retries, r.endpoint_courant, r.projection.pressure.iterations
        );
    }
    let elapsed = start.elapsed().as_secs_f64();
    let steps = samples.len();
    eprintln!(
        "{steps} steps in {elapsed:.1} s, {:.2} million cell steps/s",
        steps as f64 * grid.cell_len() as f64 / elapsed / 1e6
    );
    let [plate, expected] = estimate(reynolds);
    eprintln!("estimate: drag {expected:.5}, friction of a flat plate {plate:.5}");
    // The change between two parts of the run shows whether it has settled.
    for [from, to] in [[0.5, 0.75], [0.75, 1.]] {
        let part = samples
            .iter()
            .filter(|s| s[0] > from * end && s[0] <= to * end);
        let sum = part.fold([0.; 3], |a, s| {
            [a[0] + s[1], a[1] + s[1] * s[2], a[2] + s[1] * s[3]]
        });
        let [drag, friction] = [1, 2].map(|k| sum[k] / sum[0]);
        eprintln!(
            "{:.1} to {:.1} s: drag {drag:.5} (friction {friction:.5})",
            from * end,
            to * end
        );
    }
    Ok(())
}
