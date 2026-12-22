//! Full rotating solid. Report binary64 inventories before visualization.
//! Run with `cargo run --release --example voxel_paddle -- 30 90 1`.
#[path = "voxel_live/paddle.rs"]
mod paddle;
use rheon::{
    Axis, GridGeometry, PressureSettings,
    voxel_material::{PressureBackend, VoxelMaterialConfig},
};
use std::error::Error;

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let [density, swing, seconds] = args.as_slice() else {
        return Err("expected cells/m, degrees and seconds".into());
    };
    let density = density.parse::<u32>()?;
    let swing = swing.parse::<u32>()?;
    let seconds = seconds.parse::<f64>()?;
    if !(matches!(density, 30 | 60)
        && (30..=120).contains(&swing)
        && 0. < seconds
        && seconds <= 10.)
    {
        return Err("choose 30 or 60 cells/m, 30 to 120 degrees and up to 10 s".into());
    }
    let nx = u64::from(density) * 4 / 5;
    let grid = GridGeometry::at_cell_density([nx, nx * 3 / 8, nx], density, [0.; 3])?;
    let config = VoxelMaterialConfig {
        pressure: PressureSettings {
            relative_residual: 1e-12,
            absolute_residual: 1e-16,
            divergence_limit: 1e-7,
            max_iterations: 1600,
        },
        gravity: [0., -9.81, 0.],
        memory_limit: 512 << 20,
    };
    let mut tank = paddle::build(grid, config, PressureBackend::Multigrid)?;
    let radians = f64::from(swing).to_radians();
    println!(
        "s,dt,retries,split,births,deaths,water_m3,gas_m3,mixed_m3,max_u,sweep_div,end_div,volume_error_m3,fragment_error_m3,phase_error_m3,dual_error_kg,pressure_work_j,courant,endpoint_courant"
    );
    let mut steps = 0;
    while seconds - tank.state().time() > 64. * f64::EPSILON * seconds.max(1.) {
        let start = tank.state().time();
        let dt = (1. / 240_f64).min(seconds - start);
        let (r, retries) = paddle::advance(&mut tank, radians, dt)
            .map_err(|e| format!("step {steps} at {start}: {e:?}"))?;
        let s = tank.state();
        let t = r.transport;
        let v = s
            .cut_cell_geometry()
            .ok_or("missing geometry")?
            .fluid_volumes();
        let mixed_liquid = |f| if f > 0.01 && f < 0.99 { f } else { 0. };
        let mut mixed = s
            .liquid_fraction()
            .iter()
            .zip(v)
            .map(|(&f, v)| mixed_liquid(f) * v)
            .sum::<f64>();
        for part in tank.fragments() {
            let parent = s.liquid_fraction()[part.cell];
            mixed += part.volume_m3 * (mixed_liquid(part.liquid_fraction) - mixed_liquid(parent));
        }
        let speed = [Axis::X, Axis::Y, Axis::Z]
            .into_iter()
            .flat_map(|a| s.velocity(a))
            .map(|x| x.abs())
            .chain(tank.fragment_apertures().map(|p| p.velocity_m_s.abs()))
            .fold(0., f64::max);
        let [water, gas] = t.phase_volumes;
        if (water - 0.06005).abs() > 1e-11
            || (gas - 0.13055).abs() > 1e-11
            || !s.liquid_fraction().iter().all(|f| (0.0..=1.).contains(f))
            || tank.fragments().count() != 2 * t.split_cells
            || (r.endpoint_courant - speed * r.dt * f64::from(density)).abs() > 1e-12
            || r.endpoint_courant > 1.
        {
            return Err("accepted blade inventory invalid".into());
        }
        println!(
            "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
            r.time,
            r.dt,
            retries,
            t.split_cells,
            t.new_fluid_cells,
            t.new_dry_cells,
            water,
            gas,
            mixed,
            speed,
            r.sweep_projection.actual_divergence_max,
            r.projection.actual_divergence_max,
            t.max_volume_error_m3,
            t.max_fragment_error_m3,
            t.max_phase_error_m3,
            t.dual_mass_error_kg,
            r.sweep_pressure_work_j,
            t.volume_courant,
            r.endpoint_courant
        );
        steps += 1;
    }
    Ok(())
}
