//! Drag of a Wigley hull held fixed in a stream with waves, as in a towing tank.
//! Run with `cargo run --release --features parallel --example voxel_ship -- 100 0.316 10`.
use rheon::{
    Axis, PressureSettings,
    voxel_material::{
        CrossingBodies, Inflow, MaterialPair, MaterialProperties, MomentumTransport, MovingCutTank,
        OpenFace, PressureBackend, RigidWallVelocity, StretchedGrid, VoxelMaterialConfig,
        VoxelMaterialPhysics,
    },
};
use std::{error::Error, f64::consts::PI, time::Instant};

#[path = "common/wigley.rs"]
mod wigley;
use wigley::{DENSITY, GRAVITY, INSET, LENGTH, VISCOSITY, hull};

/// Equal voxels around the hull and the whole tank. The stream runs along x,
/// and the still surface is at a height of zero. The tank ends at the middle
/// of the hull.
const CORE: [[f64; 2]; 3] = [[-0.6, 0.65], [0., 0.12], [-0.13, 0.11]];
const DOMAIN: [[f64; 2]; 3] = [[-1.6, 3.], [0., 2.], [-1.5, 0.4]];
const GROWTH: f64 = 1.12;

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
