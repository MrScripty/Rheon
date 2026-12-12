//! Through-flow in the unit cube. Only the physical exterior faces
//! contribute to this volume audit, including after block growth.
use super::bracket_schedule;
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
    inlet_net: f64,
    outlet_net: f64,
    backflow: f64,
    max_error: f64,
}

impl OpenRun {
    pub fn new(path: Option<PathBuf>) -> Result<Self, Box<dyn Error>> {
        let mut csv = path.map(File::create_new).transpose()?.map(BufWriter::new);
        if let Some(out) = &mut csv {
            writeln!(out, "{}", bracket_schedule::OPEN)?;
        }
        Ok(Self {
            csv,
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
                "{},{:e},{:e},{pressure:e},{shear:e},{inlet:e},{out:e},{backflow:e},{}",
                r.generation,
                r.time,
                r.dt,
                u8::from(expanded)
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
