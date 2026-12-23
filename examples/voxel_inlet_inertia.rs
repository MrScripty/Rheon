//! Frozen inlet acceleration on the unshifted unit-cube bracket.
//! voxel_inlet_inertia cpu-mg|cuda-mg N
//! A single projection gives the response to 1 m/s² at density 1 kg/m³.
//! One ordinary ramp step from rest samples zero transport and viscosity.
//! The pressure projection imposes the full velocity increment at the inlet.
#[path = "support/pressure_geometry.rs"]
mod pressure_geometry;

use pressure_geometry::{LIMIT, SETTINGS};
use rheon::{
    Axis, CutCellGeometry, GridGeometry,
    voxel_material::{
        Inflow, MaterialPair, MaterialProperties, OpenBoundaries, OpenFace, OpenMomentum,
        PressureBackend, ProjectionReport, VoxelMaterialConfig, VoxelMaterialPhysics,
        VoxelMaterialSimulation as Simulation, VoxelMaterialState,
    },
};
use std::{error::Error, io::Write};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const HEADER: &str = "backend,n,applied_n,cell_n,linear_n,quadratic_n,inlet_pa,energy_m3,divergence_s_inv,iterations";
const SOLID: f64 = 0.44 * 0.21 * (0.58 + 0.37);
const DT: f64 = 0.001;
const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];

fn initial(
    grid: GridGeometry,
    cut: Option<&CutCellGeometry>,
    backend: PressureBackend,
) -> Result<Simulation> {
    let fluid = MaterialProperties::new(1., 0.)?;
    let materials = MaterialPair::new(fluid, fluid);
    let fraction = vec![1.; grid.cell_len()];
    let inflow = Inflow {
        liquid_fraction: 1.,
        temperature_kelvin: 300.,
    };
    let mut open = OpenBoundaries::default();
    open.0[0] = [
        Some(OpenFace::VelocityInlet {
            speed_m_s: DT,
            inflow,
        }),
        Some(OpenFace::Pressure {
            pressure_pa: 0.,
            inflow,
        }),
    ];
    let physics = VoxelMaterialPhysics {
        open_boundaries: open,
        ..Default::default()
    };
    let config = VoxelMaterialConfig {
        pressure: SETTINGS,
        gravity: [0.; 3],
        memory_limit: LIMIT,
    };
    Ok(match cut {
        Some(cut) => Simulation::new_with_cut_cells(
            grid, materials, &fraction, config, physics, backend, cut,
        )?,
        None => Simulation::new_with_pressure_backend(
            grid, materials, &fraction, config, physics, backend,
        )?,
    })
}

// The constructor starts with a compatible inflow. Clear that field
// through the public ramp API and take one interval. The step-start
// transport velocity is zero, so only the inlet drives the pressure.
fn project(owner: &mut Simulation) -> Result<(ProjectionReport, OpenMomentum)> {
    owner.enable_inlet_ramp(DT)?;
    if AXES
        .iter()
        .any(|&a| owner.state().velocity(a).iter().any(|&v| v != 0.))
    {
        return Err("expected a ramp starting from rest".into());
    }
    let (report, budget) = owner.step_with_open_momentum(DT, |_| false)?;
    if report.dt != DT || budget.transport_ns != [0.; 3] || budget.momentum_before_ns != [0.; 3] {
        return Err("not an isolated unit inlet acceleration".into());
    }
    Ok((report.projection, budget))
}

fn integrals(state: &VoxelMaterialState, pressure: &[f64]) -> (f64, f64) {
    let grid = state.geometry();
    let n = grid.counts()[0];
    let h = grid.spacing()[0];
    // The inlet is a full square of unit area. Extend the cell-centre
    // pressure to the inlet using dp/dx = -rho * acceleration = -1 Pa/m.
    let inlet = pressure.iter().step_by(n).sum::<f64>() * h * h + 0.5 * h;
    // Use aperture volumes A*h, independent of the staggered mass used
    // for the applied load. Exterior faces carry half a spacing.
    let mut total = 0.;
    let mut carry = 0.;
    for (d, axis) in AXES.into_iter().enumerate() {
        let areas = state.cut_cell_geometry().map(|cut| cut.open_areas(axis));
        let stride = n.pow(d as u32);
        for (i, &u) in state.velocity(axis).iter().enumerate() {
            let area = areas.map_or(h * h, |a| a[i]);
            let j = i / stride % (n + 1);
            let length = if j == 0 || j == n { 0.5 * h } else { h };
            let term = u * u * area * length - carry;
            let next = total + term;
            carry = (next - total) - term;
            total = next;
        }
    }
    (inlet, total / DT.powi(2))
}

fn run(mut args: impl Iterator<Item = String>, mut out: impl Write) -> Result<()> {
    let backend = args.next().ok_or("expected cpu-mg or cuda-mg")?;
    let solver = match backend.as_str() {
        "cpu-mg" => PressureBackend::Multigrid,
        "cuda-mg" => PressureBackend::CudaMultigrid,
        _ => return Err("expected cpu-mg or cuda-mg".into()),
    };
    let n: usize = args.next().ok_or("expected voxels per metre")?.parse()?;
    if !(8..=256).contains(&n) || args.next().is_some() {
        return Err("expected a single grid edge from 8 to 256".into());
    }
    let cut = pressure_geometry::geometry(n, 0.)?;
    let mut owner = initial(cut.geometry().clone(), Some(&cut), solver)?;
    drop(cut);
    let (report, budget) = project(&mut owner)?;
    let state = owner.state();
    let pressure = state.pressure().ok_or("missing projected pressure")?;
    let load = state.cut_pressure_balance_for(pressure)?.total;
    let (inlet, energy) = integrals(state, pressure);
    let reaction = (budget.solid_pressure_ns[0] - budget.pressure_discretization_ns[0]) / DT;
    if (reaction - load.applied_n[0]).abs() > 1e-9
        || (inlet - budget.momentum_after_ns[0] / DT - load.applied_n[0]).abs() > 1e-9
        || (inlet - energy).abs() > 1e-9
        || (inlet - 1. - load.cell_n[0]).abs() > 1e-9
    {
        return Err("inlet energy or impulse mismatch".into());
    }
    let values = [
        load.applied_n[0],
        load.cell_n[0],
        load.linear_n[0],
        load.quadratic_n[0],
        inlet,
        energy,
        report.actual_divergence_max,
    ];
    if !values.iter().all(|v| v.is_finite()) {
        return Err("nonfinite inlet response".into());
    }
    writeln!(out, "{HEADER}")?;
    write!(out, "{backend},{n}")?;
    for v in values {
        write!(out, ",{v:.17e}")?;
    }
    writeln!(out, ",{}", report.pressure.iterations)?;
    Ok(())
}

fn main() -> Result<()> {
    run(std::env::args().skip(1), std::io::stdout().lock())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} vs {expected}");
    }

    fn row(backend: &str) -> [f64; 7] {
        let mut bytes = Vec::new();
        run([backend, "8"].into_iter().map(str::to_owned), &mut bytes).unwrap();
        let csv = String::from_utf8(bytes).unwrap();
        let mut lines = csv.lines();
        assert_eq!(lines.next(), Some(HEADER));
        let mut fields = lines.next().unwrap().split(',');
        assert_eq!(fields.next(), Some(backend));
        assert_eq!(fields.next(), Some("8"));
        let values = std::array::from_fn(|_| fields.next().unwrap().parse().unwrap());
        assert!(fields.next().unwrap().parse::<usize>().unwrap() > 0);
        assert!(fields.next().is_none() && lines.next().is_none());
        values
    }

    #[test]
    fn empty_channel_has_uniform_acceleration_and_linear_head() {
        let grid = GridGeometry::new([8; 3], [0.125; 3], [0.; 3]).unwrap();
        let mut owner = initial(grid, None, PressureBackend::Multigrid).unwrap();
        project(&mut owner).unwrap();
        let state = owner.state();
        let p = state.pressure().unwrap();
        for (i, &p) in p.iter().enumerate() {
            close(p, 1. - (0.5 + (i % 8) as f64) / 8.);
        }
        for axis in AXES {
            for &u in state.velocity(axis) {
                close(u / DT, if axis == Axis::X { 1. } else { 0. });
            }
        }
        let (inlet, energy) = integrals(state, p);
        close(inlet, 1.);
        close(energy, 1.);
        assert_eq!(state.generation(), 1);
        assert_eq!(state.time(), DT);
    }

    #[test]
    fn bracket_inlet_balances_work_flux_and_staggered_momentum() {
        let [applied, cell, linear, quadratic, inlet, energy, divergence] = row("cpu-mg");
        assert!(divergence < 1e-9);
        assert!([applied, cell, linear, quadratic].iter().all(|&v| v > 0.));
        assert!((linear - quadratic).abs() > 1e-6);
        // Pressure power crosses the inlet alone. Unit through-flow
        // also gives unit axial momentum with aperture volumes.
        close(inlet, energy);
        close(inlet, 1. + cell);

        // Reconstruct the actual impulse independently, distributing
        // half of each wet cell's mass to each incident X face.
        let cut = pressure_geometry::geometry(8, 0.).unwrap();
        // Check the projection in isolation with an explicit predictor.
        let owner = initial(
            cut.geometry().clone(),
            Some(&cut),
            PressureBackend::Multigrid,
        )
        .unwrap();
        let state = owner.state();
        let mut ws = rheon::voxel_material::MaterialProjectionWorkspace::new_with_backend(
            state,
            LIMIT,
            PressureBackend::Multigrid,
        )
        .unwrap();
        let mut u0 = vec![0.; 9 * 8 * 8];
        let zero = u0.clone();
        for row in u0.chunks_exact_mut(9) {
            row[0] = DT;
        }
        let solution = ws
            .project(state, [&u0, &zero, &zero], DT, SETTINGS, || false)
            .unwrap();
        let loads = state
            .cut_pressure_balance_for(solution.pressure())
            .unwrap()
            .total;
        close(loads.applied_n[0], applied);
        close(loads.linear_n[0], linear);
        close(loads.quadratic_n[0], quadratic);
        let u = solution.velocity(Axis::X);
        let mut rate = 0.;
        let mut flux = [0.; 9];
        for k in 0..8 {
            for j in 0..8 {
                for (i, total) in flux.iter_mut().enumerate() {
                    let face = cut.geometry().face_index(Axis::X, [i, j, k]).unwrap();
                    *total += cut.open_areas(Axis::X)[face] * u[face] / DT;
                    if i < 8 {
                        let cell = cut.geometry().cell_index([i, j, k]).unwrap();
                        rate += cut.fluid_volumes()[cell] * (u[face] + u[face + 1]) / (2. * DT);
                    }
                }
            }
        }
        for f in flux {
            close(f, 1.);
        }
        close(inlet, applied + rate);
    }

    #[test]
    fn rejects_bad_arguments_without_partial_output() {
        for args in [
            "",
            "cpu-mg",
            "gpu 8",
            "cpu-mg x",
            "cpu-mg 7",
            "cuda-mg 257",
            "cpu-mg 8 0",
        ] {
            let mut out = Vec::new();
            assert!(
                run(args.split_whitespace().map(str::to_owned), &mut out).is_err(),
                "{args}"
            );
            assert!(out.is_empty());
        }
    }

    #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
    #[test]
    #[ignore = "requires a CUDA device"]
    fn cuda_matches_cpu_inlet_response() {
        for (cuda, cpu) in row("cuda-mg").into_iter().zip(row("cpu-mg")) {
            close(cuda, cpu);
        }
    }
}
