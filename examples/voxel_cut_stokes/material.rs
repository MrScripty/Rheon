//! Same continuous velocity and pressure, this time including advection.
use super::{
    AXES, MU, PERIOD, PressureBackend, RHO, Result, Solution, TAU, amplitude, distance, exact,
};
use crate::{LIMIT, SETTINGS};
use rheon::voxel_material::{
    ForcedCutSimulation, MaterialPair, MaterialProperties, MomentumTransport, NoSlipWalls,
    VoxelMaterialConfig, VoxelMaterialPhysics, VoxelMaterialSimulation,
};
use std::fmt::Write;

pub(super) const METHODS: [&str; 4] = ["donor", "centered", "planar", "average"];

fn mean_square(step: usize, steps: usize) -> f64 {
    let phase = 2. * TAU / steps as f64;
    0.5 - 0.5 * ((step as f64 * phase).sin() - ((step - 1) as f64 * phase).sin()) / phase
}

impl Solution<'_> {
    pub(super) fn drive(
        &self,
        input: &mut super::Fields,
        convection: &super::Fields,
        step: usize,
        steps: usize,
    ) {
        self.forcing(None, input, step, steps);
        let factor = mean_square(step, steps);
        for (field, advective) in input.iter_mut().zip(convection) {
            for (b, &c) in field.iter_mut().zip(advective) {
                *b += factor * c;
            }
        }
    }
}

pub(super) fn simulation(
    cut: &rheon::CutCellGeometry,
    backend: PressureBackend,
    rule: &str,
    accelerated: bool,
) -> Result<ForcedCutSimulation> {
    let grid = cut.geometry();
    let fluid = MaterialProperties::new(RHO, MU)?;
    let mut base = VoxelMaterialSimulation::new_with_cut_cells(
        grid.clone(),
        MaterialPair::new(fluid, fluid),
        &vec![0.; grid.cell_len()],
        VoxelMaterialConfig {
            memory_limit: LIMIT,
            pressure: SETTINGS,
            gravity: [0.; 3],
        },
        VoxelMaterialPhysics {
            no_slip_walls: NoSlipWalls([[true; 2]; 3]),
            momentum_transport: if rule == "donor" {
                MomentumTransport::DonorCell
            } else {
                MomentumTransport::Centered
            },
            ..Default::default()
        },
        backend,
        cut,
    )?;
    if rule == "planar" {
        base.enable_planar_wall_traction()?;
    }
    if accelerated && backend == PressureBackend::CudaMultigrid {
        if rule == "donor" {
            base.enable_cuda_viscosity(LIMIT)?;
        } else {
            base.enable_cuda_bulk(LIMIT)?;
        }
    }
    let mut sim = ForcedCutSimulation::new(base)?;
    if rule == "average" {
        sim.enable_averaged_wall_traction()?;
    }
    Ok(sim)
}

pub(super) fn run(
    name: &str,
    backend: PressureBackend,
    solution: &Solution<'_>,
    shift: f64,
    steps: usize,
    mode: &str,
) -> Result<String> {
    let cut = solution.cut;
    let grid = cut.geometry();
    let n = grid.counts()[0];
    let convection = exact::convection(cut, shift)?;
    let mut input = AXES.map(|axis| vec![0.; grid.face_len(axis)]);
    let peaks = matches!(mode, "donor-peaks" | "outer-peaks");
    let quadratic = matches!(mode, "outer" | "outer-peaks" | "average-outer");
    let mode = if peaks {
        "donor"
    } else if mode == "outer" {
        "material"
    } else {
        mode.trim_end_matches("-outer")
    };
    let mut out = String::from(concat!(
        "backend,n,shift_cells,steps,method,step,iterations,time_s,amplitude,speed_rms_m_s,speed_max_m_s,unit_rms_m_s,",
        "pressure_rms_pa,pressure_max_pa,shear_rms_pa,shear_max_pa,unit_shear_rms_pa,unit_shear_max_pa,",
        "shear_force_error_n,pressure_force_error_n,quadratic_force_error_n,divergence_s_inv,bound_s_inv,",
        "before_j,viscous_j,dissipation_w,explicit_j,body_j"
    ));
    if peaks {
        out.push_str(",axis,face_x_m,face_y_m,face_z_m,speed_m_s,exact_m_s,wall_x_m,wall_y_m,wall_z_m,normal_x,normal_y,normal_z");
    }
    out.push('\n');
    for rule in METHODS
        .into_iter()
        .filter(|m| (mode == "material" && *m != "average") || mode == *m)
    {
        let mut sim = simulation(cut, backend, rule, true)?;
        let suffix = if quadratic {
            sim.enable_quadratic_outer_walls()?;
            "-outer"
        } else {
            ""
        };
        for step in 1..=steps {
            solution.drive(&mut input, &convection, step, steps);
            let r = sim.step(
                PERIOD / steps as f64,
                input.each_ref().map(Vec::as_slice),
                |_| false,
            )?;
            let state = sim.state();
            let p = state.pressure().ok_or("missing pressure")?;
            let a = amplitude(step, steps);
            let mut values = vec![state.time(), a];
            let errors = solution.errors(
                AXES.map(|axis| state.velocity(axis)),
                p,
                state.cut_wall_shear_pa(),
                a,
            )?;
            values.extend(errors.fields);
            let v = r.step.viscosity;
            let surface = state.cut_pressure_balance_for(p)?.total;
            values.extend([
                distance(
                    v.wall_reaction.force_n,
                    solution.shear_force.map(|x| x * amplitude(step - 1, steps)),
                ),
                distance(surface.applied_n, solution.pressure_force),
                distance(surface.quadratic_n, solution.pressure_force),
                r.step.projection.actual_divergence_max,
                v.spectral_bound,
                v.kinetic_before,
                v.kinetic_after,
                v.dissipation,
                v.explicit_correction_j,
                r.work_j,
            ]);
            if peaks {
                values.extend(errors.speed);
                values.extend(errors.wall);
            }
            write!(
                out,
                "{name},{n},{shift},{steps},{rule}{suffix},{step},{}",
                r.step.projection.pressure.iterations
            )?;
            for value in values {
                if !value.is_finite() {
                    return Err("nonfinite material comparison".into());
                }
                write!(out, ",{value:.17e}")?;
            }
            out.push('\n');
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn squared_amplitude_integrates_over_every_interval() {
        for steps in [4, 7, 16, 33] {
            for i in 1..=steps {
                let reference = (0..1024)
                    .map(|j| {
                        let t = (i as f64 - 1. + (j as f64 + 0.5) / 1024.) / steps as f64;
                        (TAU * t).sin().powi(2)
                    })
                    .sum::<f64>()
                    / 1024.;
                assert!((mean_square(i, steps) - reference).abs() < 2e-7);
            }
        }
    }
}
