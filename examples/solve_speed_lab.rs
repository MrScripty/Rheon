//! Whole-step timings with field capture outside the clock.
//! Run with `voxel|voxel-mg|voxel-cuda|voxel-cuda-mg|gas NX[xNYxNZ] workers steps scenario`.
//! Voxel scenarios are `motion`, `obstacle`, `mirrored`, `hydrostatic` and `rest`.
//! Gas scenarios are `acoustic` and `sod`.
use rheon::voxel_material::{
    MaterialPair, PressureBackend, VoxelMaterialConfig, VoxelMaterialPhysics,
    VoxelMaterialSimulation,
};
use rheon::{Axis, CompressibleSimulation, GridGeometry, IdealGas, PressureSettings, SolidBox};
use std::{error::Error, time::Instant};

type LabError = Box<dyn Error + Send + Sync>;

struct Measurement {
    samples: Vec<f64>,
    fingerprint: u64,
    iterations: usize,
    attempts: usize,
}

impl Measurement {
    fn new(steps: usize) -> Self {
        Self {
            samples: Vec::with_capacity(steps),
            fingerprint: 0xcbf29ce484222325,
            iterations: 0,
            attempts: 0,
        }
    }

    fn record(&mut self, values: impl IntoIterator<Item = f64>) {
        for value in values {
            self.fingerprint = (self.fingerprint ^ value.to_bits()).wrapping_mul(0x100000001b3);
        }
    }

    fn print(&self, time: f64, bytes: usize) {
        println!(
            "accepted_time={time:.17} managed_bytes={bytes} fingerprint={:016x} iterations={} attempts={}",
            self.fingerprint, self.iterations, self.attempts,
        );
        println!(
            "step_seconds={:.9} samples={:?}",
            self.samples.iter().sum::<f64>(),
            self.samples,
        );
    }
}

fn run_voxel(
    grid: GridGeometry,
    steps: usize,
    scenario: &str,
    backend: PressureBackend,
) -> Result<(), LabError> {
    if grid.counts().iter().any(|n| !(4..=128).contains(n)) {
        return Err("voxel counts must be between 4 and 128 on each axis".into());
    }
    let [nx, ny, _] = grid.counts();
    let fraction = match scenario {
        "motion" | "obstacle" => (0..grid.cell_len())
            .map(|i| f64::from(i % nx < nx / 2))
            .collect(),
        // Mirror the gravity-driven water column so cell zero is in air
        // for comparisons with the fixed-gauge CPU and CUDA solvers.
        "mirrored" => (0..grid.cell_len())
            .map(|i| f64::from(i % nx >= nx.div_ceil(2)))
            .collect(),
        "hydrostatic" => (0..grid.cell_len())
            .map(|i| f64::from((i / nx) % ny < ny / 2))
            .collect(),
        "rest" => vec![0.0; grid.cell_len()],
        _ => return Err("unknown voxel scenario".into()),
    };
    let config = VoxelMaterialConfig {
        gravity: if scenario == "rest" {
            [0.0; 3]
        } else {
            [0.0, -9.81, 0.0]
        },
        memory_limit: 1024 * 1024 * 1024,
        pressure: PressureSettings {
            relative_residual: 1e-11,
            absolute_residual: 1e-12,
            divergence_limit: 1e-8,
            max_iterations: 2000,
        },
    };
    let physics = VoxelMaterialPhysics {
        solid_box: if matches!(scenario, "obstacle" | "mirrored") {
            let counts = grid.counts();
            Some(SolidBox::new(
                &grid,
                counts.map(|n| 3 * n / 8),
                counts.map(|n| (5 * n).div_ceil(8)),
            )?)
        } else {
            None
        },
        ..Default::default()
    };
    let mut simulation = VoxelMaterialSimulation::new_with_pressure_backend(
        grid,
        MaterialPair::water_air(),
        &fraction,
        config,
        physics,
        backend,
    )?;
    let mut max_divergence = 0.0_f64;
    let mut max_residual = 0.0_f64;
    let mut first_mass: Option<[f64; 2]> = None;
    let mut max_mass_drift = [0.0_f64; 2];
    let mut measurement = Measurement::new(steps);
    for _ in 0..steps {
        let started = Instant::now();
        let report = simulation.step(0.002, |_| false)?;
        measurement.samples.push(started.elapsed().as_secs_f64());
        let pressure = report.projection.pressure;
        let reference = first_mass.get_or_insert(report.phase_masses);
        for d in 0..2 {
            max_mass_drift[d] =
                max_mass_drift[d].max((report.phase_masses[d] - reference[d]).abs());
        }
        measurement.iterations += pressure.iterations;
        max_divergence = max_divergence.max(report.projection.actual_divergence_max);
        max_residual = max_residual.max(pressure.true_residual_l2);
        measurement.attempts += report.attempts;
        let state = simulation.state();
        measurement.record(state.liquid_fraction().iter().copied());
        for axis in [Axis::X, Axis::Y, Axis::Z] {
            measurement.record(state.velocity(axis).iter().copied());
        }
        measurement.record(
            state
                .pressure()
                .ok_or("missing accepted pressure")?
                .iter()
                .copied(),
        );
        measurement.record([
            report.time,
            report.dt,
            pressure.true_residual_l2,
            pressure.true_residual_max,
            pressure.predicted_divergence_max,
            report.projection.actual_divergence_max,
            report.attempts as f64,
        ]);
    }
    println!(
        "pressure_backend={backend:?} max_divergence={max_divergence:e} max_residual_l2={max_residual:e}"
    );
    if let Some(load) = simulation.last_report().and_then(|r| r.solid_load) {
        println!(
            "final_pressure_force_n={:?} max_mass_change_since_step_one_kg={max_mass_drift:?}",
            load.pressure.force_n
        );
    }
    measurement.print(simulation.state().time(), simulation.allocated_bytes());
    Ok(())
}

fn run_gas(grid: GridGeometry, steps: usize, scenario: &str) -> Result<(), LabError> {
    let sod = match scenario {
        "acoustic" => false,
        "sod" => true,
        _ => return Err("unknown gas scenario".into()),
    };
    let eos = IdealGas::new(1.4, 287.05)?;
    let mut simulation =
        CompressibleSimulation::from_fn(grid, eos, 0.45, 128 * 1024 * 1024, |_, [x, y, z]| {
            let wave = 0.001 * (std::f64::consts::TAU * (x + y - 2.0 * z)).cos();
            let (density, pressure) = if sod && x > 0.5 {
                (0.125, 0.1)
            } else {
                (1.0 + wave, 1.0 + 1.4 * wave)
            };
            eos.conservative(density, [wave, -wave, 0.5 * wave], pressure)
                .expect("bounded analytic fixture")
        })?;
    let mut measurement = Measurement::new(steps);
    for _ in 0..steps {
        let started = Instant::now();
        let report = simulation.step(0.005, |_| false)?;
        measurement.samples.push(started.elapsed().as_secs_f64());
        measurement.attempts += usize::from(report.attempts);
        measurement.record(simulation.view().conservative.iter().flatten().copied());
        measurement.record([
            report.time,
            report.accepted_dt,
            report.incident_acoustic_rate,
            report.cfl_bound,
            report.controlling_cell as f64,
            f64::from(report.attempts),
            report.diagnostics.min_density,
            report.diagnostics.min_pressure,
            report.diagnostics.min_internal_energy_density,
            report.diagnostics.min_temperature,
            report.diagnostics.max_speed,
            report.diagnostics.max_mach,
        ]);
        measurement.record(report.diagnostics.totals);
        measurement.record(report.ledger_residual);
        measurement.record(report.initial_total_drift);
    }
    measurement.print(simulation.view().time, simulation.allocated_bytes());
    Ok(())
}

fn main() -> Result<(), LabError> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [solver, shape, workers, steps, scenario] = args.as_slice() else {
        return Err(
            "expected voxel|voxel-mg|voxel-cuda|voxel-cuda-mg|gas NX[xNYxNZ] workers steps scenario".into(),
        );
    };
    let dimensions = shape
        .split('x')
        .map(str::parse)
        .collect::<Result<Vec<u64>, _>>()?;
    let counts = match dimensions.as_slice() {
        [n] => [*n; 3],
        [nx, ny, nz] => [*nx, *ny, *nz],
        _ => return Err("expected NX or NXxNYxNZ".into()),
    };
    let workers: usize = workers.parse()?;
    let steps: usize = steps.parse()?;
    if !(1..=256).contains(&workers) || !(1..=4096).contains(&steps) {
        return Err("workers or steps out of range".into());
    }
    let grid = GridGeometry::new(counts, counts.map(|n| 1.0 / n as f64), [0.0; 3])?;
    match solver.as_str() {
        "gas" if workers == 1 => run_gas(grid, steps, scenario),
        "gas" => Err("the compressible solver uses one worker".into()),
        "voxel" | "voxel-mg" | "voxel-cuda" | "voxel-cuda-mg" => {
            let backend = match solver.as_str() {
                "voxel-mg" => PressureBackend::Multigrid,
                "voxel-cuda" => PressureBackend::Cuda,
                "voxel-cuda-mg" => PressureBackend::CudaMultigrid,
                _ => PressureBackend::Cpu,
            };
            #[cfg(feature = "parallel")]
            {
                let scheduler = rheon::CpuScheduler::new();
                rayon::ThreadPoolBuilder::new()
                    .num_threads(workers)
                    .build_scoped(
                        |thread| scheduler.scope(|| thread.run()),
                        |pool| pool.install(|| run_voxel(grid, steps, scenario, backend)),
                    )?
            }
            #[cfg(not(feature = "parallel"))]
            {
                if workers != 1 {
                    return Err("multiple workers require the parallel feature".into());
                }
                run_voxel(grid, steps, scenario, backend)
            }
        }
        _ => Err("unknown solver".into()),
    }
}
