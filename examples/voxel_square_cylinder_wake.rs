//! Laminar vortex shedding from a grid-aligned square cylinder at Re=100.
#[path = "support/wake.rs"]
mod wake;

use rheon::{
    Axis, GridGeometry, PressureSettings, SolidBox,
    voxel_material::{
        Inflow, MAX_VOXEL_AXIS_CELLS, MaterialPair, MaterialProperties, MomentumTransport,
        OpenBoundaries, OpenFace, PressureBackend, VoxelMaterialConfig, VoxelMaterialPhysics,
        VoxelMaterialSimulation,
    },
};
use wake::upward_crossing_periods;

const SPAN: [bool; 3] = [false, false, true];
const SAMPLE_DT: f64 = 0.2;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let resolution = args.next().map_or(Ok(4), |v| v.parse::<u64>())?;
    let backend = match args.next().as_deref() {
        None | Some("cpu") => PressureBackend::Cpu,
        Some("multigrid") => PressureBackend::Multigrid,
        Some("cuda") => PressureBackend::Cuda,
        Some("cuda-mg") => PressureBackend::CudaMultigrid,
        _ => return Err("choose cpu, multigrid, cuda or cuda-mg pressure".into()),
    };
    let duration = args.next().map_or(Ok(120), |v| v.parse::<u64>())?;
    if !(4..=MAX_VOXEL_AXIS_CELLS as u64 / 20).contains(&resolution)
        || duration == 0
        || args.next().is_some()
    {
        return Err(
            "usage: voxel_square_cylinder_wake [4–12 cells/width] [cpu|multigrid|cuda|cuda-mg] [positive seconds]"
                .into(),
        );
    }
    let samples = duration.checked_mul(5).ok_or("sample count overflow")?;
    let h = 1.0 / resolution as f64;
    let max_dt = SAMPLE_DT * h;
    let grid = GridGeometry::new(
        [16 * resolution, 20 * resolution, 4],
        [h, h, 0.25],
        [0.0; 3],
    )?;
    let r = resolution as usize;
    let solid =
        SolidBox::new_with_periodic_axes(&grid, [4 * r, 10 * r, 0], [5 * r, 11 * r, 4], SPAN)?;
    let reservoir = Inflow {
        liquid_fraction: 1.0,
        temperature_kelvin: 293.15,
    };
    let mut open = OpenBoundaries::default();
    open.0[0] = [
        Some(OpenFace::VelocityInlet {
            speed_m_s: 1.0,
            inflow: reservoir,
        }),
        Some(OpenFace::Pressure {
            pressure_pa: 0.0,
            inflow: reservoir,
        }),
    ];
    let fluid = MaterialProperties::new(1.0, 0.01)?;
    let mut sim = VoxelMaterialSimulation::new_with_pressure_backend(
        grid.clone(),
        MaterialPair::new(fluid, fluid),
        &vec![1.0; grid.cell_len()],
        VoxelMaterialConfig {
            pressure: PressureSettings {
                relative_residual: 1e-9,
                absolute_residual: 1e-11,
                divergence_limit: 1e-7,
                max_iterations: 2000,
            },
            gravity: [0.0; 3],
            memory_limit: 128 << 20,
        },
        VoxelMaterialPhysics {
            periodic_axes: SPAN,
            solid_box: Some(solid),
            open_boundaries: open,
            momentum_transport: MomentumTransport::LimitedLinear,
            ..Default::default()
        },
        backend,
    )?;
    // Probe at x = 7 m and y = 10.5 m. For odd resolutions the centre
    // is halfway between two grid edges.
    let probes =
        [10 * r + r / 2, 10 * r + r.div_ceil(2)].map(|y| vorticity_faces(&grid, [7 * r, y, 1]));
    let initial_mass = (grid.cell_len() - 4 * r * r) as f64 * grid.cell_volume();
    let mut expected_mass = initial_mass;
    let mut max_mass_error = 0.0_f64;
    let mut window = Vec::new();
    window.try_reserve_exact(usize::try_from(samples - samples / 2)?)?;
    println!(
        "Re=100, {resolution} cells/width, {backend:?} pressure, grid={:?}, maximum dt={max_dt:.6} s, blockage=5%",
        grid.counts()
    );
    let mut min_accepted_dt = max_dt;
    let mut previous = None;
    let mut latest = None::<(f64, [f64; 3])>;
    for sample in 1..=samples {
        let target_time = sample as f64 * SAMPLE_DT;
        while latest.is_none_or(|(time, _)| time < target_time) {
            let report = sim.step(max_dt, |_| false)?;
            min_accepted_dt = min_accepted_dt.min(report.dt);
            expected_mass += report.transport.open_exchange[0]
                .iter()
                .map(|face| face.volume_in_m3[0] - face.volume_out_m3[0])
                .sum::<f64>();
            max_mass_error = max_mass_error.max((report.phase_masses[0] - expected_mass).abs());
            let load = report.solid_load.expect("cylinder load");
            // Dynamic pressure is 0.5 Pa and projected area is 1 m².
            let drag = 2.0 * (load.pressure.force_n[0] + load.viscosity.force_n[0]);
            let lift = 2.0 * (load.pressure.force_n[1] + load.viscosity.force_n[1]);
            let u = sim.state().velocity(Axis::X);
            let v = sim.state().velocity(Axis::Y);
            let vorticity = probes
                .into_iter()
                .map(|[v_lo, v_hi, u_lo, u_hi]| (v[v_hi] - v[v_lo] - (u[u_hi] - u[u_lo])) / h)
                .sum::<f64>()
                * 0.5;
            previous = latest;
            latest = Some((report.time, [drag, lift, vorticity]));
        }
        // Sampling does not schedule integration steps. Short remainders at a
        // sample time can magnify roundoff in the interval pressure and load.
        let (before, lo) = previous.expect("accepted endpoint before sample");
        let (after, hi) = latest.expect("accepted endpoint after sample");
        let weight = (target_time - before) / (after - before);
        let [drag, lift, vorticity] = std::array::from_fn(|d| lo[d] + weight * (hi[d] - lo[d]));
        if sample > samples / 2 {
            window.push([drag, lift, vorticity]);
        }
        if sample % 25 == 0 || sample == samples {
            println!(
                "t={:.1} s, C_D={drag:.5}, C_L={lift:.5}, wake ω_z={vorticity:.5} s^-1",
                target_time
            );
        }
    }
    let mean: [f64; 3] = std::array::from_fn(|d| {
        window.iter().map(|sample| sample[d]).sum::<f64>() / window.len() as f64
    });
    let rms: [f64; 3] = std::array::from_fn(|d| {
        (window
            .iter()
            .map(|sample| (sample[d] - mean[d]).powi(2))
            .sum::<f64>()
            / window.len() as f64)
            .sqrt()
    });
    println!(
        "last-half mean C_D={:.6}, RMS lift={:.6}, RMS wake vorticity={:.6} s^-1",
        mean[0], rms[1], rms[2]
    );
    for (label, d) in [("lift", 1), ("wake vorticity", 2)] {
        let periods =
            upward_crossing_periods(window.iter().map(|sample| sample[d] - mean[d]), SAMPLE_DT);
        let strouhal: Vec<_> = periods.iter().map(|period| 1.0 / period).collect();
        println!("{label} complete-cycle St={strouhal:?}");
    }
    println!(
        "smallest accepted dt={min_accepted_dt:.6e} s, maximum mass-balance error={max_mass_error:e} kg"
    );
    Ok(())
}

fn vorticity_faces(grid: &GridGeometry, [x, y, z]: [usize; 3]) -> [usize; 4] {
    [
        grid.face_index(Axis::Y, [x - 1, y, z]).unwrap(),
        grid.face_index(Axis::Y, [x, y, z]).unwrap(),
        grid.face_index(Axis::X, [x, y - 1, z]).unwrap(),
        grid.face_index(Axis::X, [x, y, z]).unwrap(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wake_probe_evaluates_both_derivatives_at_the_same_grid_edge() {
        let grid = GridGeometry::new([8; 3], [0.25; 3], [0.0; 3]).unwrap();
        let [v_lo, v_hi, u_lo, u_hi] = vorticity_faces(&grid, [3, 5, 1]);
        // The Y array has eight x positions. The X array has nine.
        let x = |face: usize| (face % 8) as f64 * 0.25 + 0.125;
        let y = |face: usize| (face / 9 % 8) as f64 * 0.25 + 0.125;
        let derivative_v = (x(v_hi).powi(2) - x(v_lo).powi(2)) / 0.25;
        let derivative_u = (y(u_hi).powi(2) - y(u_lo).powi(2)) / 0.25;
        assert_eq!(derivative_v - derivative_u, 2.0 * (0.75 - 1.25));
    }
}
