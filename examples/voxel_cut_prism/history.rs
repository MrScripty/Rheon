//! Step checks and CSV in the units used by voxel_prism_drag.
use super::{Case, PRESSURE, RAMP, Result, SIDE, SPEED, bands::Forces};
use rheon::{
    Axis, CutCellGeometry,
    voxel_material::{OpenMomentum, PressureBackend, VoxelMaterialStepReport as Step},
};
use std::io::Write;

pub(super) const HEADER: &str = concat!(
    "backend,n,steps,scheme,shift_x_cells,step,time_s,dt_s,pressure_n,shear_n,applied_pressure_n,",
    "normal_n,constrained_shear_n,dual_blocked_n,closure_ns,divergence_s_inv,iterations,",
    "momentum_before_ns,momentum_after_ns,transport_ns,dual_exterior_ns,prescribed_change_ns,",
    "exterior_pressure_ns,exterior_viscosity_ns,inlet_m3,outlet_m3,backflow_m3,lift_n,span_force_n,",
    "shape,min_wet_fraction,p0_n,s0_n,p1_n,s1_n,p2_n,s2_n,p3_n,s3_n,p4_n,s4_n,p5_n,s5_n,p6_n,s6_n,p7_n,s7_n"
);

fn speed(t: f64) -> f64 {
    let s = (t / RAMP).min(1.);
    SPEED * s * s * (3. - 2. * s)
}

pub(super) fn check_momentum(
    cut: &CutCellGeometry,
    u: &[f64],
    r: &Step,
    b: &OpenMomentum,
) -> Result<()> {
    let g = cut.geometry();
    let nx = g.counts()[0];
    let h = g.spacing()[0];
    let mut mass_sum = 0.;
    let mut flux_sum = 0.;
    // The solver uses wet half-cell masses for momentum. Integrating
    // section fluxes instead gives duct length times prescribed speed.
    // A cut cell's volume generally differs from h times its face area.
    let rows = u
        .chunks_exact(nx + 1)
        .zip(cut.open_areas(Axis::X).chunks_exact(nx + 1));
    for ((vel, area), vol) in rows.zip(cut.fluid_volumes().chunks_exact(nx)) {
        let mut mass = 0.;
        let mut flux = 0.;
        for i in 0..nx {
            mass += vol[i] * (vel[i] + vel[i + 1]);
            flux += area[i] * vel[i] + area[i + 1] * vel[i + 1];
        }
        mass_sum += mass * 0.5;
        flux_sum += flux * 0.5 * h;
    }
    let defect = 4. * r.projection.actual_divergence_max + 1e-12;
    let change = 0.5 * h * (speed(r.time) - speed(r.interval_start));
    if !mass_sum.is_finite()
        || !flux_sum.is_finite()
        || (mass_sum - b.momentum_after_ns[0]).abs() > 1e-12
        || (flux_sum - 2. * speed(r.time)).abs() > defect
        || (b.prescribed_change_ns[0] - change).abs() > 1e-13
    {
        return Err(format!(
            "step {} failed section flux or wet mass momentum check",
            r.generation
        )
        .into());
    }
    Ok(())
}

fn volumes(r: &Step) -> Result<[f64; 3]> {
    let [low, high] = r.transport.open_exchange[0];
    let inlet = low.volume_in_m3[0] - low.volume_out_m3[0];
    let outlet = high.volume_out_m3[0];
    let backflow = high.volume_in_m3[0];
    let expected = r.dt / 6.
        * (speed(r.interval_start) + 4. * speed(r.interval_start + r.dt * 0.5) + speed(r.time));
    let balanced = r.interval_start.is_finite()
        && inlet > 0.
        && backflow >= 0.
        && outlet >= 0.
        && (inlet - expected).abs() <= expected * 1e-10
        && (inlet + backflow - outlet).abs() <= 1e-10
        && (r.phase_masses[0] - (2. - SIDE.powi(2))).abs() <= 1e-10
        && r.phase_masses[1] == 0.;
    if !balanced {
        return Err(format!("step {} failed inlet volume or mass check", r.generation).into());
    }
    Ok([inlet, outlet, backflow])
}

impl Case {
    pub(super) fn record(
        &self,
        out: &mut Vec<u8>,
        step: usize,
        r: &Step,
        b: &OpenMomentum,
        bins: &Forces,
        min_wet: f64,
    ) -> Result<()> {
        let dt = r.dt;
        let load = r.solid_load.ok_or("missing prism load")?;
        let p = load.pressure.force_n;
        let shear = load.viscosity.force_n;
        let [inlet, outlet, backflow] = volumes(r)?;
        for d in 0..3 {
            if b.solid_pressure_ns[d] != dt * p[d]
                || b.solid_viscosity_ns[d] != dt * shear[d]
                || !b.closure_ns[d].is_finite()
                || b.closure_ns[d].abs() > 1e-10
            {
                return Err(
                    format!("step {step} failed load or momentum check on axis {d}").into(),
                );
            }
        }
        for (j, total) in [p[0], shear[0]].into_iter().enumerate() {
            let sum = bins.iter().map(|pair| pair[j]).sum::<f64>();
            if !sum.is_finite() || (sum - total).abs() > 1e-10 {
                return Err(format!(
                    "step {step} wall forces {sum} N disagree with surface load {total} N"
                )
                .into());
            }
        }
        let applied = (b.solid_pressure_ns[0] - b.pressure_discretization_ns[0]) / dt;
        let closure = b.closure_ns.into_iter().map(f64::abs).fold(0., f64::max);
        let forces = [
            r.time,
            dt,
            p[0],
            shear[0],
            applied,
            b.solid_normal_ns[0] / dt,
            b.constrained_shear_ns[0] / dt,
            b.dual_blocked_ns[0] / dt,
            closure,
            r.projection.actual_divergence_max,
        ];
        let balance = [
            b.momentum_before_ns[0],
            b.momentum_after_ns[0],
            b.transport_ns[0],
            b.dual_exterior_ns[0],
            b.prescribed_change_ns[0],
            b.pressure_ns[0].iter().sum(),
            b.viscosity_ns[0].iter().sum(),
            inlet,
            outlet,
            backflow,
            p[1] + shear[1],
            p[2] + shear[2],
        ];
        if !forces.iter().chain(&balance).all(|v| v.is_finite())
            || !(0.0..=PRESSURE.divergence_limit).contains(&r.projection.actual_divergence_max)
        {
            return Err(format!("invalid result at step {step}").into());
        }
        let backend = if self.backend == PressureBackend::Multigrid {
            "cpu-mg"
        } else {
            "cuda-mg"
        };
        let (scheme, wall) = self.scheme_label();
        write!(
            out,
            "{backend},{},{},{scheme}{wall},{},{step}",
            self.n, self.steps, self.shift
        )?;
        for value in forces {
            write!(out, ",{value:.17e}")?;
        }
        write!(out, ",{}", r.projection.pressure.iterations)?;
        for value in balance {
            write!(out, ",{value:.17e}")?;
        }
        write!(out, ",{},{min_wet:.17e}", self.shape.name())?;
        for [pressure, shear] in bins {
            write!(out, ",{pressure:.17e},{shear:.17e}")?;
        }
        writeln!(out)?;
        Ok(())
    }
}
