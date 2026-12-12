//! Sphere-wake measurements at Re=100 and Re=300.
#[path = "support/wake.rs"]
mod wake;
use wake::upward_crossing_periods;

use rheon::{
    Axis, GridGeometry, PressureSettings, SolidMask,
    voxel_material::{
        Inflow, MAX_VOXEL_AXIS_CELLS, MaterialPair, MaterialProperties, MomentumTransport,
        OpenBoundaries, OpenFace, PressureBackend, SolidMotion, VoxelMaterialConfig,
        VoxelMaterialPhysics, VoxelMaterialSimulation,
    },
};

const DIAMETER: f64 = 1.0;
const INFLOW: f64 = 1.0;
const CENTER: [f64; 3] = [2.0; 3];
// NETL's sphere benchmark summarizes the Taneda measurements and the
// independent Johnson–Patel prediction as L/D = 0.88–0.89 at Re=100.
const REFERENCE_LENGTH: [f64; 2] = [0.88, 0.89];
const REFERENCE_DRAG: f64 = 1.0917;
// Johnson and Patel (1999), §6.1 and §8.
const SHEDDING_REFERENCE: [f64; 2] = [0.148, 0.165];

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let resolution = args.next().map_or(Ok(4), |value| value.parse::<u64>())?;
    let max_resolution = MAX_VOXEL_AXIS_CELLS as u64 / 9;
    if !(4..=max_resolution).contains(&resolution) {
        return Err(format!(
            "choose 4–{max_resolution} cells per diameter for the 9D × 4D × 4D domain"
        )
        .into());
    }
    let momentum_transport = match args.next().as_deref() {
        None | Some("donor") => MomentumTransport::DonorCell,
        Some("limited") => MomentumTransport::LimitedLinear,
        _ => return Err("choose donor or limited momentum transport".into()),
    };
    let backend = match args.next().as_deref() {
        None | Some("cpu") => PressureBackend::Cpu,
        Some("multigrid") => PressureBackend::Multigrid,
        Some("cuda") => PressureBackend::Cuda,
        Some("cuda-mg") => PressureBackend::CudaMultigrid,
        _ => return Err("choose cpu, multigrid, cuda or cuda-mg pressure".into()),
    };
    let end_time = args.next().map_or(Ok(10), |value| value.parse::<u64>())?;
    let reynolds = args.next().map_or(Ok(100), |value| value.parse::<u32>())?;
    let temporal_refinement = args.next().map_or(Ok(1), |value| value.parse::<u64>())?;
    if end_time == 0
        || temporal_refinement == 0
        || args.next().is_some()
        || !matches!(reynolds, 100 | 300)
    {
        return Err("usage: voxel_sphere_wake [cells/diameter] [donor|limited] [cpu|multigrid|cuda|cuda-mg] [positive whole seconds] [100|300] [positive timestep refinement factor]".into());
    }
    let sample_steps = resolution
        .checked_mul(temporal_refinement)
        .ok_or("sample step count overflow")?;
    let output_steps = sample_steps
        .checked_mul(10)
        .ok_or("output step count overflow")?;
    let steps = end_time
        .checked_mul(5 * sample_steps)
        .ok_or("step count overflow")?;
    let n = [9 * resolution, 4 * resolution, 4 * resolution];
    let h = DIAMETER / resolution as f64;
    let grid = GridGeometry::new(n, [h; 3], [0.0; 3])?;
    let mut center = CENTER;
    if reynolds == 300 {
        // Break lateral symmetry with a fixed geometry and steady inlet.
        center[1] += 0.025 * DIAMETER;
    }
    let cells = (0..n[2] as usize).flat_map(|k| {
        (0..n[1] as usize).flat_map(move |j| (0..n[0] as usize).map(move |i| [i, j, k]))
    });
    let solid = SolidMask::from_cells(
        &grid,
        cells.filter(|&p| {
            let radius_squared: f64 = grid
                .cell_position(p)
                .unwrap()
                .into_iter()
                .zip(center)
                .map(|(x, center)| (x - center).powi(2))
                .sum();
            radius_squared <= (0.5 * DIAMETER).powi(2)
        }),
    )?;
    let fluid = MaterialProperties::new(1.0, INFLOW * DIAMETER / f64::from(reynolds))?;
    let reservoir = Inflow {
        liquid_fraction: 1.0,
        temperature_kelvin: 293.15,
    };
    let mut open = OpenBoundaries::default();
    open.0[0] = [
        Some(OpenFace::VelocityInlet {
            speed_m_s: INFLOW,
            inflow: reservoir,
        }),
        Some(OpenFace::Pressure {
            pressure_pa: 0.0,
            inflow: reservoir,
        }),
    ];
    let memory_limit = VoxelMaterialSimulation::minimum_payload_with_solid_mask(
        &solid,
        0.0,
        false,
        SolidMotion::Fixed,
        backend,
    )?
    .checked_add(momentum_transport.additional_payload(&grid)?)
    .ok_or("numerical payload overflow")?;
    let mut sim = VoxelMaterialSimulation::new_with_solid_mask(
        grid.clone(),
        MaterialPair::new(fluid, fluid),
        &vec![1.0; grid.cell_len()],
        VoxelMaterialConfig {
            pressure: PressureSettings {
                relative_residual: 1e-9,
                absolute_residual: 1e-11,
                divergence_limit: 1e-7,
                max_iterations: 1000,
            },
            gravity: [0.0; 3],
            memory_limit,
        },
        VoxelMaterialPhysics {
            open_boundaries: open,
            momentum_transport,
            ..Default::default()
        },
        backend,
        &solid,
    )?;
    println!(
        "Re={reynolds}, cells/diameter={resolution}, {momentum_transport:?} momentum, {backend:?} pressure, blockage={:.4}",
        std::f64::consts::PI / 64.0
    );
    if reynolds == 100 {
        println!("reference L/D={REFERENCE_LENGTH:?}, reference C_D={REFERENCE_DRAG}");
    } else {
        println!(
            "sphere center={center:?} m, laboratory reference St={SHEDDING_REFERENCE:?}, numerical reference St=0.137"
        );
    }
    println!(
        "voxelized volume={:.6} m³, continuous sphere volume={:.6} m³",
        solid.occupied_count() as f64 * grid.cell_volume(),
        std::f64::consts::PI / 6.0
    );
    let mut max_mass_error = 0.0_f64;
    let initial_mass = (grid.cell_len() - solid.occupied_count()) as f64 * grid.cell_volume();
    let mut expected_mass = initial_mass;
    let sample_dt = 0.2;
    let dt = sample_dt / sample_steps as f64;
    println!("accepted interval={dt:e} s, requested end time={end_time} s");
    let drag_scale = 0.5 * std::f64::consts::PI * (0.5 * DIAMETER * INFLOW).powi(2);
    let mut forces = Vec::new();
    if reynolds == 300 {
        forces.try_reserve_exact(usize::try_from((steps - steps / 2) / sample_steps + 1)?)?;
    }
    for iteration in 1..=steps {
        let report = sim.step(dt, |_| false)?;
        if report.dt != dt {
            return Err(format!(
                "step {iteration} accepted a smaller dt ({}) than the benchmark interval ({dt})",
                report.dt
            )
            .into());
        }
        let transfer: f64 = report
            .transport
            .open_exchange
            .iter()
            .flatten()
            .map(|f| f.volume_in_m3[0] - f.volume_out_m3[0])
            .sum();
        expected_mass += transfer;
        max_mass_error = max_mass_error.max((report.phase_masses[0] - expected_mass).abs());
        let load = report.solid_load.expect("sphere load");
        let coefficients = std::array::from_fn(|d| {
            (load.pressure.force_n[d] + load.viscosity.force_n[d]) / drag_scale
        });
        if reynolds == 300 && iteration > steps / 2 && iteration % sample_steps == 0 {
            forces.push(coefficients);
        }
        if iteration % output_steps == 0 || iteration == steps {
            let [drag, lift_y, lift_z] = coefficients;
            if reynolds == 100 {
                let (min_speed, length) = measure_wake(&sim);
                println!(
                    "t={:.3} s, C_D={drag:.5}, minimum rear-axis u/U={:.5}, L/D={length:?}",
                    report.time,
                    min_speed / INFLOW
                );
            } else {
                println!(
                    "t={:.3} s, C_D={drag:.5}, C_Y={lift_y:.5}, C_Z={lift_z:.5}",
                    report.time
                );
            }
        }
    }
    if reynolds == 300 && !forces.is_empty() {
        report_force_periods(&forces, sample_dt);
    }
    println!("maximum mass-balance error={max_mass_error:e} kg");
    Ok(())
}

fn report_force_periods(forces: &[[f64; 3]], sample_dt: f64) {
    let count = forces.len() as f64;
    let means =
        std::array::from_fn::<_, 3, _>(|d| forces.iter().map(|v| v[d]).sum::<f64>() / count);
    let rms = std::array::from_fn::<_, 3, _>(|d| {
        (forces
            .iter()
            .map(|v| (v[d] - means[d]).powi(2))
            .sum::<f64>()
            / count)
            .sqrt()
    });
    let component = if rms[1] >= rms[2] { 1 } else { 2 };
    let periods = upward_crossing_periods(
        forces.iter().map(|v| v[component] - means[component]),
        sample_dt,
    );
    let strouhal: Vec<_> = periods
        .iter()
        .map(|period| DIAMETER / (period * INFLOW))
        .collect();
    println!(
        "last-half samples={}, mean C_D={:.6}, RMS deviations={rms:?}",
        forces.len(),
        means[0]
    );
    println!(
        "lateral component={}, complete crossing periods (s)={periods:?}, per-cycle St={strouhal:?}",
        ["X", "Y", "Z"][component]
    );
}

fn measure_wake(sim: &VoxelMaterialSimulation) -> (f64, Option<f64>) {
    let state = sim.state();
    let grid = state.geometry();
    let n = grid.counts();
    let spacing = grid.spacing();
    let rear = CENTER[0] + 0.5 * DIAMETER;
    let streamwise = state.velocity(Axis::X);
    let mut previous = None::<(f64, f64)>;
    let mut minimum = f64::INFINITY;
    let mut length = None;
    for i in 1..n[0] {
        let x = i as f64 * spacing[0];
        if x <= rear {
            continue;
        }
        // The symmetry line bisects four adjacent streamwise samples.
        let y = n[1] / 2;
        let z = n[2] / 2;
        let speed = [(y - 1, z - 1), (y, z - 1), (y - 1, z), (y, z)]
            .into_iter()
            .map(|(j, k)| streamwise[grid.face_index(Axis::X, [i, j, k]).unwrap()])
            .sum::<f64>()
            / 4.0;
        minimum = minimum.min(speed);
        if let Some((before_x, before)) = previous
            && before < 0.0
            && speed >= 0.0
        {
            let reattachment = before_x - before * (x - before_x) / (speed - before);
            length = Some((reattachment - rear) / DIAMETER);
            break;
        }
        previous = Some((x, speed));
    }
    (minimum, length)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crossing_analysis_measures_complete_periods_only() {
        let dt = 0.2;
        let period = 7.3;
        let signal =
            (0..170).map(|i| (std::f64::consts::TAU * (i as f64 * dt - 1.3) / period).sin());
        let periods = upward_crossing_periods(signal, dt);
        assert_eq!(periods.len(), 4);
        assert!(
            periods
                .into_iter()
                .all(|actual| (actual - period).abs() < 0.001)
        );
        assert!(upward_crossing_periods([-1.0, -0.2, 0.05, 0.1, 0.2], dt).is_empty());
    }
}
