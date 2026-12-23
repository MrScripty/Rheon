//! Does preserving the inlet fluxes preserve the wall stress in an
//! ordinary uniform open duct? Keep the source and receiving grids separate.
use super::{BULK, Result, SstColumn};
use rheon::{
    Axis, GridGeometry, PressureSettings,
    voxel_material::{
        MomentumTransport, OpenSstSimulation, PressureBackend, SstInflow, VoxelMaterialConfig,
    },
};
use std::io::Write;

const LENGTH: f64 = 4.;
const SPAN: f64 = 2.;
const BACK: SstInflow = SstInflow {
    k: 0.001,
    omega: 10.,
};

pub(super) fn run(
    column: &SstColumn,
    n: usize,
    end: f64,
    developed: bool,
    cuda: bool,
    out: &mut impl Write,
) -> Result<()> {
    if !(2..=128).contains(&n) || !end.is_normal() || end <= 0. {
        return Err("Specify 2..128 receiver cells per half-height and a positive duration".into());
    }
    let dy = 1. / n as f64;
    let grid = GridGeometry::new([8, 2 * n as u64, 4], [LENGTH / 8., dy, SPAN / 4.], [0.; 3])?;
    let mut flow = OpenSstSimulation::new_with_channel_inlet(
        grid,
        VoxelMaterialConfig {
            gravity: [0.; 3],
            pressure: PressureSettings {
                relative_residual: 1e-10,
                absolute_residual: 1e-12,
                divergence_limit: 1e-7,
                max_iterations: 4000,
            },
            memory_limit: 256 << 20,
        },
        column,
        0.,
        BACK,
        MomentumTransport::LimitedLinear,
        if cuda {
            PressureBackend::CudaMultigrid
        } else {
            PressureBackend::Multigrid
        },
    )?;
    if developed {
        flow.enable_developed_end_shear()?;
    }
    if cuda {
        flow.enable_cuda_viscosity(128 << 20)?;
    }
    let source = |field: fn(&super::SstLayer) -> f64| {
        SPAN * column
            .layers()
            .iter()
            .zip(column.faces().windows(2))
            .map(|(q, f)| (f[1] - f[0]) * q.u * field(q))
            .sum::<f64>()
    };
    let initial = flow.state().velocity(Axis::X).to_vec();
    let wall = column
        .report()
        .ok_or("missing source solution")?
        .wall_shear_pa[0];
    let momentum_loss =
        1. - dy * SPAN * (0..2 * n).map(|j| initial[j * 9].powi(2)).sum::<f64>() / source(|q| q.u);
    let volume = LENGTH * 2. * SPAN;
    let error = |actual: f64, target: f64| ((actual - target) / target).abs();
    writeln!(
        out,
        "step,time_s,dt_s,attempts,source_n,receiver_n,source_wall_pa,bottom_pa,top_pa,pressure_pa_m,speed_drift,volume_error,k_flux_error,omega_flux_error,momentum_loss,closure_ns,work_error,divergence"
    )?;
    let limit = 0.002_f64.min(dy * dy * 3.);
    let mut dt = limit;
    while flow.state().time() < end {
        let rem = end - flow.state().time();
        let request = if rem > dt && rem - dt < dt * 1e-8 {
            0.5 * rem
        } else {
            dt.min(rem)
        };
        let (step, audit, loads) = flow.step_with_wall_loads(request, |_| false)?;
        let h = step.dt;
        let report = flow.report().ok_or("missing accepted SST report")?;
        let [lo, hi] = step.transport.open_exchange[0];
        let inflow = lo.volume_in_m3[1] / h;
        let back = hi.volume_in_m3[1] / h;
        let mass = error(inflow, 2. * BULK * SPAN);
        let k_error = error(
            report.k.inflow * volume / h,
            source(|q| q.k) + back * BACK.k,
        );
        let omega_error = error(
            report.omega.inflow * volume / h,
            source(|q| q.omega) + back * BACK.omega,
        );
        let mut walls = [0.; 2];
        for load in loads {
            walls[usize::from(!load.high)] += load.shear_pa[0] / 32.;
        }
        let p = audit.pressure_face_pa[0][0] / LENGTH;
        let speed = flow
            .state()
            .velocity(Axis::X)
            .iter()
            .zip(&initial)
            .map(|(x, y)| (x - y).abs())
            .fold(0., f64::max);
        let closure = audit.closure_ns.iter().map(|v| v.abs()).fold(0., f64::max);
        let work = (report.bulk_work - report.molecular_bulk_work - report.strain_production).abs();
        let divergence = step.projection.actual_divergence_max;
        if mass.max(k_error).max(omega_error) > 1e-9
            || closure > 1e-8
            || (matches!(column.production(), super::SstProduction::StrainWork) && work > 1e-9)
        {
            return Err("opening or work imbalance".into());
        }
        writeln!(
            out,
            "{},{},{h},{},{},{n},{wall},{},{},{p},{speed},{mass},{k_error},{omega_error},{momentum_loss},{closure},{work},{divergence}",
            flow.state().generation(),
            flow.state().time(),
            step.attempts,
            column.layers().len() / 2,
            walls[0],
            walls[1]
        )?;
        if h < request {
            dt = 0.9 * h;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nonmatching_inlet_keeps_integrated_transport() {
        let (source, _) =
            super::super::profile(24, 3., super::super::SstProduction::StrainWork, 1.).unwrap();
        let mut csv = Vec::new();
        run(&source, 8, 0.003, false, false, &mut csv).unwrap();
        let csv = String::from_utf8(csv).unwrap();
        let row: Vec<_> = csv.lines().last().unwrap().split(',').collect();
        assert_eq!(row[1], "0.003");
        assert!(row[14].parse::<f64>().unwrap() > 0.);
    }
}
