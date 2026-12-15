//! Uniform-grid viscous work and placement at each accepted interval.
use super::WallMethod;
use rheon::voxel_material::VoxelMaterialStepReport;
use std::{
    error::Error,
    fs::File,
    io::{BufWriter, Write},
    path::PathBuf,
};

pub fn offset(text: &str) -> Result<[f64; 3], Box<dyn Error>> {
    let mut parts = text.split(',');
    let mut result = [0.; 3];
    for value in &mut result {
        *value = parts
            .next()
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite())
            .ok_or("expected --translate-cells=X,Y,Z with finite values")?;
    }
    if parts.next().is_some() {
        return Err("expected --translate-cells=X,Y,Z".into());
    }
    Ok(result)
}

pub struct ViscousCsv {
    output: BufWriter<File>,
    edge: u64,
    offset: [f64; 3],
    method: WallMethod,
    forcing: bool,
}

impl ViscousCsv {
    pub fn new(
        path: PathBuf,
        edge: u64,
        offset: [f64; 3],
        method: WallMethod,
        forcing: bool,
    ) -> Result<Self, Box<dyn Error>> {
        let mut output = BufWriter::new(File::create_new(path)?);
        let extra = if method.strip_count().is_some() {
            ",implicit_damping_j,explicit_correction_j,wall_strips"
        } else {
            ""
        };
        let work = if forcing {
            ",strip_source_work_j,strip_reset_work_j"
        } else {
            ""
        };
        writeln!(
            output,
            "step,time_s,dt_s,edge,offset_x_cells,offset_y_cells,offset_z_cells,kinetic_before_j,kinetic_after_j,dissipation_w,prescribed_work_j,work_error_w,work_budget_w,identity_error_j,arithmetic_budget_j,spectral_bound_s_inv{extra}{work}"
        )?;
        Ok(Self {
            output,
            edge,
            offset,
            method,
            forcing,
        })
    }
    pub fn record(&mut self, r: &VoxelMaterialStepReport) -> Result<(), Box<dyn Error>> {
        let [x, y, z] = self.offset;
        let v = r.viscosity;
        write!(
            self.output,
            "{},{:e},{:e},{},{x:e},{y:e},{z:e},{:e},{:e},{:e},{:e},{:e},{:e},{:e},{:e},{:e}",
            r.generation,
            r.time,
            r.dt,
            self.edge,
            v.kinetic_before,
            v.kinetic_after,
            v.dissipation,
            v.prescribed_work_j,
            v.work_error,
            v.work_budget,
            v.identity_error,
            v.arithmetic_budget,
            v.spectral_bound
        )?;
        if let Some(n) = self.method.strip_count() {
            write!(
                self.output,
                ",{:e},{:e},{n}",
                v.implicit_damping_j, v.explicit_correction_j
            )?;
        }
        if self.forcing {
            write!(
                self.output,
                ",{:e},{:e}",
                v.strip_source_work_j, v.strip_reset_work_j
            )?;
        }
        writeln!(self.output)?;
        Ok(())
    }
    pub fn finish(mut self) -> std::io::Result<()> {
        self.output.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn require_a_finite_three_component_translation_and_a_distinct_uniform_output() {
        assert_eq!(offset("1,-0.25,0").unwrap(), [1., -0.25, 0.]);
        for s in [
            "",
            "1,2",
            "1,2,3,4",
            "1,,3",
            "-inf,2,3",
            "1,NaN,3",
            "0,0,1e309",
        ] {
            assert!(offset(s).is_err(), "{s}");
        }
        for args in [
            "uniform --translate-cells=0,0,0 --translate-cells=0,0,0",
            "uniform --viscous-csv=x --viscous-csv=y",
            "uniform --viscous-csv=",
            "uniform --viscous-csv=x --wall-units-csv=x",
            "uniform --viscous-csv=x --history-csv=x",
            "uniform --viscous-csv=x --schedule=x",
            "uniform --viscous-csv=x --budget-csv=x",
            "uniform --viscous-csv=x --patch-loads-csv=x",
            "uniform --viscous-csv=x x",
            "2 --viscous-csv=x",
        ] {
            let command = format!("cpu-mg 8 {args}");
            let err = crate::run(command.split_whitespace().map(str::to_owned))
                .unwrap_err()
                .to_string();
            assert!(
                err.contains("--viscous-csv") || err.contains("--translate-cells"),
                "{err}"
            );
        }
    }

    #[test]
    fn signed_translation_preserves_shape_and_accepted_viscous_work() {
        let dir = std::env::temp_dir().join(format!("rheon-shift-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let v = dir.join("viscous work.csv");
        let w = dir.join("walls.csv");
        let args = "cpu-mg 12 uniform --translate-cells=0.5,-0.5,1 --inlet=.1 --ramp-s=.002 --integrated-inlet --planar-traction --steps=3 --end-time=.003";
        crate::run(args.split_whitespace().map(str::to_owned).chain([
            format!("--viscous-csv={}", v.display()),
            format!("--wall-units-csv={}", w.display()),
        ]))
        .unwrap();
        let work = fs::read_to_string(&v).unwrap();
        let walls = fs::read_to_string(&w).unwrap();
        assert!(ViscousCsv::new(v.clone(), 12, [0.; 3], WallMethod::Full, false).is_err());
        assert_eq!(work, fs::read_to_string(&v).unwrap());
        fs::remove_file(v).unwrap();
        fs::remove_file(w).unwrap();
        fs::remove_dir(dir).unwrap();
        let mut extents = [[f64::INFINITY, f64::NEG_INFINITY]; 3];
        let mut area = 0.;
        for row in walls.lines().skip(1) {
            let r: Vec<f64> = row
                .split(',')
                .take(10)
                .map(|s| s.parse().unwrap())
                .collect();
            area += r[9];
            for d in 0..3 {
                extents[d][0] = extents[d][0].min(r[d + 3]);
                extents[d][1] = extents[d][1].max(r[d + 3]);
            }
        }
        assert!((area - 1.4198).abs() < 1e-12);
        for (d, shift) in [0.5, -0.5, 1.].into_iter().enumerate() {
            let lo = if d == 2 { 0.28 } else { 0.21 };
            assert!((extents[d][0] - lo - shift / 12.).abs() < 1e-12);
            assert!((extents[d][1] - (1. - lo) - shift / 12.).abs() < 1e-12);
        }
        assert_eq!(work.lines().count(), 4);
        for (step, row) in work.lines().skip(1).enumerate() {
            let r: Vec<f64> = row.split(',').map(|s| s.parse().unwrap()).collect();
            assert_eq!(r.len(), 16);
            assert!(r.iter().all(|v| v.is_finite()));
            assert_eq!(r[0], (step + 1) as f64);
            assert!((r[1] - r[0] * 0.001).abs() < 1e-15);
            assert!((r[2] - 0.001).abs() < 1e-15);
            assert_eq!(r[3..7], [12., 0.5, -0.5, 1.]);
            assert!(r[9] > 0. && r[15] > 0.);
            assert!(r[11] <= r[12] && r[13] <= r[14]);
            let change = r[8] - r[7] - r[10];
            assert!(change <= r[14] && change + r[9] * r[2] >= -r[14]);
        }
    }
}
