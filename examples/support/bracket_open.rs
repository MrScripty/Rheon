//! Through-flow in the unit cube. Only the physical exterior faces
//! contribute to this volume audit, including after block growth.
use super::{WallMethod, bracket_schedule};
use rheon::voxel_material::{
    Inflow, OpenBoundaries, OpenExchange, OpenFace, VoxelMaterialStepReport,
};
use std::{
    error::Error,
    fs::File,
    io::{BufWriter, Write},
    path::PathBuf,
};

pub fn boundaries(speed_m_s: f64) -> OpenBoundaries {
    let inflow = Inflow {
        liquid_fraction: 1.,
        temperature_kelvin: 300.,
    };
    let mut open = OpenBoundaries::default();
    open.0[0] = [
        Some(OpenFace::VelocityInlet { speed_m_s, inflow }),
        Some(OpenFace::Pressure {
            pressure_pa: 0.,
            inflow,
        }),
    ];
    open
}

#[derive(Default)]
pub struct OpenRun {
    csv: Option<BufWriter<File>>,
    suffix: String,
    inlet_net: f64,
    outlet_net: f64,
    backflow: f64,
    max_error: f64,
}

impl OpenRun {
    pub fn new(path: Option<PathBuf>, method: WallMethod) -> Result<Self, Box<dyn Error>> {
        let mut csv = path.map(File::create_new).transpose()?.map(BufWriter::new);
        let (column, suffix) = method.csv_suffix();
        if let Some(out) = &mut csv {
            writeln!(out, "{}{column}", bracket_schedule::OPEN)?;
        }
        Ok(Self {
            csv,
            suffix,
            ..Self::default()
        })
    }

    fn measure(&mut self, [low, high]: [OpenExchange; 2]) -> Result<[f64; 3], Box<dyn Error>> {
        let volume = |v: [f64; 2]| v[0] + v[1];
        let inlet = volume(low.volume_in_m3) - volume(low.volume_out_m3);
        let out = volume(high.volume_out_m3);
        let backflow = volume(high.volume_in_m3);
        let outlet = out - backflow;
        let error = (inlet - outlet).abs();
        self.inlet_net += inlet;
        self.outlet_net += outlet;
        self.backflow += backflow;
        if ![self.inlet_net, self.outlet_net, self.backflow, error]
            .into_iter()
            .all(f64::is_finite)
        {
            return Err("nonfinite open volume balance".into());
        }
        self.max_error = self.max_error.max(error);
        Ok([inlet, out, backflow])
    }

    pub fn record(
        &mut self,
        r: VoxelMaterialStepReport,
        faces: [OpenExchange; 2],
        expanded: bool,
    ) -> Result<(), Box<dyn Error>> {
        let [inlet, out, backflow] = self.measure(faces)?;
        if let Some(csv) = &mut self.csv {
            let load = r.solid_load.ok_or("missing solid load")?;
            let pressure = load.pressure.force_n[0];
            let shear = load.viscosity.force_n[0];
            if !(pressure + shear).is_finite() {
                return Err("nonfinite open surface force".into());
            }
            writeln!(
                csv,
                "{},{:e},{:e},{pressure:e},{shear:e},{inlet:e},{out:e},{backflow:e},{}{}",
                r.generation,
                r.time,
                r.dt,
                u8::from(expanded),
                self.suffix
            )?;
        }
        Ok(())
    }

    pub fn finish(self, count: usize) -> Result<(), Box<dyn Error>> {
        if let Some(mut csv) = self.csv {
            csv.flush()?;
            println!("history_csv_rows={count}");
        }
        println!(
            "inlet_net_m3={:.9e} outlet_net_m3={:.9e} outlet_backflow_m3={:.9e} max_step_volume_error_m3={:.9e}",
            self.inlet_net, self.outlet_net, self.backflow, self.max_error
        );
        Ok(())
    }
}

// Optional uniform or composite impulse ledger. Keep the original through-flow
// history usable by existing comparisons and schedule replay.
pub struct MomentumCsv {
    csv: BufWriter<File>,
    target: f64,
    ramp: f64,
    wall_value: usize,
    integrated: bool,
}

impl MomentumCsv {
    pub fn new(
        path: PathBuf,
        target: f64,
        ramp: Option<f64>,
        method: WallMethod,
        integrated: bool,
        nested: bool,
    ) -> Result<Self, Box<dyn Error>> {
        let mut csv = BufWriter::new(File::create_new(path)?);
        let (wall_column, wall_value) = method.budget_field();
        writeln!(
            csv,
            "step,time_s,dt_s,target_m_s,ramp_s,{wall_column},inlet_start_m_s,inlet_end_m_s,inlet_pa,outlet_pa,pressure_x_n,viscous_x_n,residual_x_ns,inlet_center_pa,momentum_before_x_ns,momentum_after_x_ns,transport_x_ns,gravity_x_ns,prescribed_change_x_ns,inlet_pressure_x_ns,outlet_pressure_x_ns,inlet_viscosity_x_ns,outlet_viscosity_x_ns,wall_shear_x_ns,solid_pressure_x_ns,solid_viscosity_x_ns,solid_normal_x_ns,pressure_discretization_x_ns,transport_residual_x_ns,pressure_residual_x_ns,viscosity_residual_x_ns,operator_residual_x_ns,dual_exterior_x_ns,dual_blocked_x_ns,closure_x_ns,inlet_trace_x_ns,outlet_trace_x_ns,constrained_shear_x_ns,integrated{}",
            if nested {
                ",parent_edge,low_x,low_y,low_z,high_x,high_y,high_z,expanded,momentum_after_transfer_x_ns,transfer_x_ns,transfer_closure_x_ns,interface_advection_x_ns,advection_into_fine_x_ns,interface_viscosity_x_ns,matched_pressure_x_ns,pressure_feedback_x_ns,interface_pressure_x_ns,trace_reset_x_ns,perimeter_advection_x_ns,perimeter_viscosity_x_ns,pressure_work_residual_j"
            } else {
                ""
            }
        )?;
        Ok(Self {
            csv,
            target,
            ramp: ramp.unwrap_or(0.),
            wall_value,
            integrated,
        })
    }

    pub fn record(
        &mut self,
        report: &VoxelMaterialStepReport,
        balance: &rheon::voxel_material::OpenMomentum,
        before: OpenBoundaries,
        after: OpenBoundaries,
        nested: Option<(
            &rheon::voxel_material::RefinedCutCells,
            &rheon::voxel_material::RefinedOpenMomentum,
        )>,
    ) -> Result<(), Box<dyn Error>> {
        let speed = |open: OpenBoundaries| match open.0[0][0] {
            Some(OpenFace::VelocityInlet { speed_m_s, .. }) => Ok(speed_m_s),
            _ => Err("expected a low X inlet"),
        };
        let load = report.solid_load.ok_or("missing solid load")?;
        write!(
            self.csv,
            "{},{:e},{:e},{:e},{:e},{}",
            report.generation, report.time, report.dt, self.target, self.ramp, self.wall_value
        )?;
        for value in [
            speed(before)?,
            speed(after)?,
            balance.pressure_face_pa[0][0],
            balance.pressure_face_pa[0][1],
            load.pressure.force_n[0],
            load.viscosity.force_n[0],
            balance.residual_ns[0],
            balance.pressure_pa[0][0],
            balance.momentum_before_ns[0],
            balance.momentum_after_ns[0],
            balance.transport_ns[0],
            balance.gravity_ns[0],
            balance.prescribed_change_ns[0],
            balance.pressure_ns[0][0],
            balance.pressure_ns[0][1],
            balance.viscosity_ns[0][0],
            balance.viscosity_ns[0][1],
            balance.wall_shear_ns[0],
            balance.solid_pressure_ns[0],
            balance.solid_viscosity_ns[0],
            balance.solid_normal_ns[0],
            balance.pressure_discretization_ns[0],
            balance.transport_residual_ns[0],
            balance.pressure_residual_ns[0],
            balance.viscosity_residual_ns[0],
            balance.operator_residual_ns[0],
            balance.dual_exterior_ns[0],
            balance.dual_blocked_ns[0],
            balance.closure_ns[0],
            balance.viscosity_trace_ns[0][0],
            balance.viscosity_trace_ns[0][1],
            balance.constrained_shear_ns[0],
        ] {
            if !value.is_finite() {
                return Err("nonfinite open impulse balance".into());
            }
            write!(self.csv, ",{value:e}")?;
        }
        write!(self.csv, ",{}", u8::from(self.integrated))?;
        if let Some((flow, audit)) = nested {
            let accepted = flow.last_report().ok_or("missing refined report")?;
            let block = flow.block();
            write!(self.csv, ",{}", flow.coarse().geometry().counts()[0])?;
            for x in block.lower().into_iter().chain(block.upper()) {
                write!(self.csv, ",{x}")?;
            }
            write!(
                self.csv,
                ",{}",
                u8::from(accepted.transfer_momentum_change_ns.is_some())
            )?;
            for value in [
                audit.momentum_after_transfer_ns[0],
                audit.transfer_ns[0],
                audit.transfer_closure_ns[0],
                audit.interface_advection_ns[0],
                audit.advection_into_fine_ns[0],
                audit.interface_viscosity_ns[0],
                audit.matched_pressure_ns[0],
                audit.pressure_feedback_ns[0],
                audit.interface_pressure_ns[0],
                audit.trace_reset_ns[0],
                audit.perimeter_advection_ns[0],
                audit.perimeter_viscosity_ns[0],
            ] {
                if !value.is_finite() {
                    return Err("nonfinite composite impulse".into());
                }
                write!(self.csv, ",{value:e}")?;
            }
            write!(self.csv, ",")?;
            if let Some(work) = accepted.pressure_work_residual_j {
                write!(self.csv, "{work:e}")?;
            }
        }
        writeln!(self.csv)?;
        Ok(())
    }

    pub fn finish(mut self) -> Result<(), Box<dyn Error>> {
        self.csv.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outlet_backflow_is_inward_and_errors_do_not_cancel_between_steps() {
        let mut run = OpenRun::default();
        let mut faces = [OpenExchange::default(); 2];
        faces[0].volume_in_m3[0] = 1.;
        faces[1].volume_in_m3[0] = 0.25;
        faces[1].volume_out_m3[0] = 1.5;
        assert_eq!(run.measure(faces).unwrap(), [1., 1.5, 0.25]);
        faces[1].volume_out_m3[0] = 1.;
        run.measure(faces).unwrap();
        assert_eq!(run.backflow, 0.5);
        assert_eq!(run.inlet_net, 2.);
        assert_eq!(run.outlet_net, 2.);
        assert_eq!(run.max_error, 0.25);
    }
}
