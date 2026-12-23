//! Check the full channel solution against time steps of the 3D MAC solver.
use super::{BULK, Result};
use rheon::{
    Axis, GridGeometry, PressureSettings,
    voxel_material::{
        ForcedCutSimulation, MAX_VOXEL_AXIS_CELLS, MaterialPair, MomentumTransport, NoSlipWalls,
        PressureBackend, SstProduction, VoxelMaterialConfig, VoxelMaterialPhysics,
        VoxelMaterialSimulation, sst_column::SstColumn,
    },
};
use std::io::Write;

const LIMIT: usize = 256 << 20;
const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];

fn channel(grid: &GridGeometry, column: &SstColumn, cuda: bool) -> Result<ForcedCutSimulation> {
    let fluid = column.fluid();
    let sim = VoxelMaterialSimulation::new_with_pressure_backend(
        grid.clone(),
        MaterialPair::new(fluid, fluid),
        &vec![0.; grid.cell_len()],
        VoxelMaterialConfig {
            gravity: [0.; 3],
            pressure: PressureSettings {
                relative_residual: 1e-10,
                absolute_residual: 1e-12,
                divergence_limit: 1e-7,
                max_iterations: 2000,
            },
            memory_limit: LIMIT,
        },
        VoxelMaterialPhysics {
            periodic_axes: [true, false, true],
            no_slip_walls: NoSlipWalls([[false; 2], [true; 2], [false; 2]]),
            momentum_transport: MomentumTransport::Centered,
            ..Default::default()
        },
        if cuda {
            PressureBackend::CudaMultigrid
        } else {
            PressureBackend::Cpu
        },
    )?;
    let mut flow = ForcedCutSimulation::new_channel(sim)?;
    let q = column.layers();
    flow.initialize_channel_velocity(|axis, [_, y, _]| if axis == Axis::X { q[y].u } else { 0. })?;
    let (k, omega): (Vec<_>, Vec<_>) = (0..grid.cell_len())
        .map(|i| {
            let layer = q[i / grid.counts()[0] % q.len()];
            (layer.k, layer.omega)
        })
        .unzip();
    flow.enable_channel_sst_with_production(&k, &omega, column.production())?;
    if cuda {
        flow.enable_cuda_viscosity(LIMIT)?;
    } else {
        flow.enable_channel_modes()?;
    }
    Ok(flow)
}

fn relative(value: f64, expected: f64) -> f64 {
    if value == expected {
        0.
    } else if expected == 0. || !value.is_finite() {
        f64::INFINITY
    } else {
        ((value - expected) / expected).abs()
    }
}

pub(super) fn check(
    column: &SstColumn,
    steps: usize,
    cuda: bool,
    out: &mut impl Write,
) -> Result<()> {
    let q = column.layers();
    let ny = q.len();
    if !(4..=MAX_VOXEL_AXIS_CELLS).contains(&ny)
        || !ny.is_multiple_of(2)
        || !(1..=10000).contains(&steps)
    {
        return Err("Expected an even, supported full channel and 1..10000 steps".into());
    }
    let height = column.faces()[ny];
    let dy = height / ny as f64;
    if column
        .faces()
        .iter()
        .enumerate()
        .any(|(i, &y)| (y - i as f64 * dy).abs() > 16. * f64::EPSILON * height)
    {
        return Err("The periodic 3D check requires uniform layers".into());
    }
    let reference = column.report().ok_or("Missing steady column report")?;
    let [ref_low, ref_high] = reference.wall_shear_pa;
    let ref_drive = column.fluid().density() * reference.acceleration_m_s2;
    let grid = GridGeometry::new([4, ny as u64, 4], [1., dy, 1.], [0.; 3])?;
    let volume = grid.cell_len() as f64 * grid.cell_volume();
    let area = volume / height;
    let mut flow = channel(&grid, column, cuda)?;
    let n = ny / 2;
    let production = match column.production() {
        SstProduction::StrainWork => "matched",
        SstProduction::CellGradient => "gradient",
    };
    writeln!(
        out,
        "n,production,cuda,step,time_s,dt_s,attempts,wall_low_ref_pa,wall_high_ref_pa,wall_low_pa,wall_high_pa,drive_ref_pa_m,drive_pa_m,velocity_max_abs,k_max_rel,omega_max_rel,k_defect,omega_defect,courant"
    )?;
    for step in 1..=steps {
        let r = flow.step_channel_at_bulk_speed(0.01, Axis::X, BULK, |_| false)?;
        let budget = flow.channel_sst_report().ok_or("Missing 3D SST report")?;
        let (k, omega) = flow.channel_sst().ok_or("Missing 3D SST fields")?;
        let mut du = 0_f64;
        let mut dk = 0_f64;
        let mut dw = 0_f64;
        // Test both periodic copies and the transverse components as well
        // as the streamwise profile. No cross-section averaging is used.
        for axis in AXES {
            let stride = grid.face_counts(axis)[0];
            for (i, &u) in flow.state().velocity(axis).iter().enumerate() {
                if !u.is_finite() {
                    return Err(
                        format!("Nonfinite {axis:?} velocity at face {i}, step {step}").into(),
                    );
                }
                let expected = if axis == Axis::X {
                    q[i / stride % ny].u
                } else {
                    0.
                };
                du = du.max((u - expected).abs());
            }
        }
        for (i, (&energy, &frequency)) in k.iter().zip(omega).enumerate() {
            let layer = q[i / grid.counts()[0] % ny];
            dk = dk.max(relative(energy, layer.k));
            dw = dw.max(relative(frequency, layer.omega));
        }
        let [low, high] = r.step.viscosity.domain_wall_force_n[1].map(|force| force[0] / area);
        let drive = r.impulse_ns[0] / (volume * r.step.dt);
        writeln!(
            out,
            "{n},{production},{cuda},{step},{},{},{},{ref_low},{ref_high},{low},{high},{ref_drive},{drive},{du},{dk},{dw},{},{},{}",
            flow.state().time(),
            r.step.dt,
            r.step.attempts,
            budget.k.defect,
            budget.omega.defect,
            budget.courant
        )?;
        let errors = [
            du,
            dk,
            dw,
            low - ref_low,
            high - ref_high,
            drive - ref_drive,
        ];
        if errors.iter().any(|v| !v.is_finite() || v.abs() > 1e-7) {
            return Err(format!("3D drift at {production} step {step} in u, k, omega, low and high stress, drive {errors:?}").into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::profile;
    use super::*;

    #[test]
    fn full_3d_steps_preserve_both_column_production_modes() -> Result<()> {
        for mode in [SstProduction::StrainWork, SstProduction::CellGradient] {
            let (column, _) = profile(16, 0., mode, 1.)?;
            let mut csv = Vec::new();
            check(&column, 5, false, &mut csv)?;
            assert_eq!(std::str::from_utf8(&csv)?.lines().count(), 6);
        }
        Ok(())
    }

    #[test]
    fn stretched_faces_are_rejected_before_sampling_the_3d_grid() -> Result<()> {
        let (column, _) = profile(16, 1., SstProduction::CellGradient, 1.)?;
        let mut csv = Vec::new();
        let err = check(&column, 1, false, &mut csv).unwrap_err();
        assert!(err.to_string().contains("uniform"));
        assert!(csv.is_empty());
        Ok(())
    }
}
