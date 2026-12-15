//! Compare the same dynamic signal with and without a known body force.
use super::{
    Projection, Result, SETTINGS, pressure_flow,
    pressure_work::{AXES, DT, GRADIENT, RHO, SOLID, compare, links, predictor},
};
use rheon::{CutCellGeometry, voxel_material::VoxelMaterialState};
use std::io::Write;

const DYNAMIC: [f64; 3] = [0.31, 0.22, -0.16];
const HEADER: &str = "backend,n,shift_cells,case,axis,iterations,divergence_s_inv,pressure_rms_pa,speed_rms_m_s,speed_max_m_s,head_gradient_pa_m,dynamic_gradient_pa_m,free_volume_m3,blocked_volume_m3,constrained_volume_m3,flux_volume_m3,free_force_n,free_power_w,divergence_power_w,boundary_power_w,defect_power_w,abs_defect_power_w,gravity_force_n,gravity_power_w,potential_flux_power_w,dynamic_power_w,reaction_correction_n,end_force_n,cell_force_n,linear_force_n,applied_force_n,exact_force_n,kinetic_change_j,correction_j,head_shift_pressure_max_pa,head_shift_speed_max_m_s";

// This independent copy belongs to the benchmark, never to the solver.
// Keep it only between the two projections that compare full fields.
struct Reference {
    pressure: Vec<f64>,
    velocity: [Vec<f64>; 3],
}

impl Reference {
    fn errors(
        &self,
        cut: &CutCellGeometry,
        p: &[f64],
        u: [&[f64]; 3],
        head: [f64; 3],
    ) -> (f64, f64) {
        let grid = cut.geometry();
        let n = grid.counts()[0];
        let h = grid.spacing()[0];
        let mut peak = 0_f64;
        // Compare differences from the wet origin cell. Each sealed
        // pressure field is free to choose a different constant offset.
        for (i, &v) in cut.fluid_volumes().iter().enumerate() {
            if v == 0. {
                continue;
            }
            let [x, y, z] = [i % n, i / n % n, i / n / n].map(|j| j as f64 * h);
            let expected = head[0] * x + head[1] * y + head[2] * z;
            let change = (p[i] - p[0]) - (self.pressure[i] - self.pressure[0]);
            peak = peak.max((change - expected).abs());
        }
        let mut speed = 0_f64;
        for (baseline, loaded) in self.velocity.iter().zip(u) {
            for (a, b) in baseline.iter().zip(loaded) {
                speed = speed.max((b - a).abs());
            }
        }
        (peak, speed)
    }
}

pub(super) fn run(
    backend: &str,
    state: &VoxelMaterialState,
    shift_cells: f64,
    ws: &mut Projection,
    mut out: impl Write,
) -> Result<()> {
    let cut = state.cut_cell_geometry().ok_or("missing bracket")?;
    let n = state.geometry().counts()[0];
    let shift = shift_cells / n as f64;
    let mut reference = None;
    writeln!(out, "{HEADER}")?;
    for name in ["hydro", "flow", "dynamic", "loaded", "matched"] {
        let target = pressure_flow::target(cut, shift, if name == "hydro" { 0. } else { DT });
        let total = if name == "dynamic" { DYNAMIC } else { GRADIENT };
        let dynamic = if matches!(name, "hydro" | "flow") {
            [0.; 3]
        } else {
            DYNAMIC
        };
        let head = std::array::from_fn(|d| total[d] - dynamic[d]);
        let gravity = head.map(|x| x / RHO);
        let input = if matches!(name, "dynamic" | "matched") {
            let mut input = target.clone();
            links(cut, |d, f, v, area| {
                let factor = if name == "matched" {
                    area * state.geometry().spacing()[d] / v
                } else {
                    1.
                };
                input[d][f] += DT * (head[d] + dynamic[d] * factor) / RHO;
            });
            input
        } else {
            // Bit-for-bit identical predictor for flow and loaded, and
            // for the standard and unsplit controls in the original CSV.
            predictor(cut, &target, false)
        };
        let result = ws.project_cut_hydrostatic(
            state,
            input.each_ref().map(Vec::as_slice),
            gravity,
            DT,
            SETTINGS,
            || false,
        )?;
        let p = result.pressure();
        let u = AXES.map(|axis| result.velocity(axis));
        let (pressure_change, speed_change) = match name {
            "dynamic" => {
                reference = Some(Reference {
                    pressure: p.to_vec(),
                    velocity: u.map(<[f64]>::to_vec),
                });
                (0., 0.)
            }
            "loaded" => reference
                .take()
                .ok_or("missing no-gravity control")?
                .errors(cut, p, u, head),
            _ => (0., 0.),
        };
        let work = state.cut_hydrostatic_work_for(p, u, gravity)?;
        let pressure = work.pressure;
        let load = state.cut_pressure_balance_for(p)?.total;
        let check = compare(cut, &target, &input, &result, total);
        let report = result.report();
        for (d, axis) in ["x", "y", "z"].into_iter().enumerate() {
            let applied = load.cell_n[d] + work.reaction_correction_n[d];
            let values = [
                report.actual_divergence_max,
                check.pressure_rms,
                check.speed_rms,
                check.speed_max,
                head[d],
                dynamic[d],
                pressure.free_volume_m3[d],
                pressure.blocked_volume_m3[d],
                pressure.constrained_volume_m3[d],
                pressure.flux_volume_m3[d],
                pressure.free_force_n[d],
                pressure.free_power_w[d],
                pressure.divergence_power_w[d],
                pressure.boundary_power_w[d],
                pressure.defect_power_w[d],
                pressure.abs_defect_power_w[d],
                work.gravity_force_n[d],
                work.gravity_power_w[d],
                work.potential_flux_power_w[d],
                work.dynamic_power_w[d],
                work.reaction_correction_n[d],
                check.exterior[d],
                load.cell_n[d],
                load.linear_n[d],
                applied,
                -SOLID * total[d],
                check.kinetic[d],
                check.correction[d],
                pressure_change,
                speed_change,
            ];
            write!(
                out,
                "{backend},{n},{shift_cells},{name},{axis},{}",
                report.pressure.iterations
            )?;
            for value in values {
                if !value.is_finite() {
                    return Err("nonfinite gravity comparison".into());
                }
                write!(out, ",{value:.17e}")?;
            }
            writeln!(out)?;
        }
    }
    Ok(())
}
