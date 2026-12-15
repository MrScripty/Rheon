//! Interval pressure and viscous traction on the fixed bracket geometry.
use super::{WallMethod, cut_wall_work::check_power};
use rheon::{
    CutCellWall,
    voxel_material::{CutWallLoad, VoxelMaterialStepReport},
};
use std::{
    error::Error,
    fs::File,
    io::{BufWriter, Write},
    path::PathBuf,
};

const HEADER: &str = "step,time_s,dt_s,patch,cell,x_m,y_m,z_m,ax_m2,ay_m2,az_m2,pressure_pa,cell_pressure_pa,shear_x_pa,shear_y_pa,shear_z_pa";

pub struct PatchCsv {
    csv: BufWriter<File>,
    suffix: String,
    with_work: bool,
    rows: u64,
}

impl PatchCsv {
    pub fn new(path: PathBuf, method: WallMethod, with_work: bool) -> Result<Self, Box<dyn Error>> {
        let mut csv = BufWriter::new(File::create_new(path)?);
        let (column, suffix) = method.csv_suffix();
        let power = if with_work {
            ",shear_dissipation_w"
        } else {
            ""
        };
        writeln!(csv, "{HEADER}{power}{column}")?;
        Ok(Self {
            csv,
            suffix,
            with_work,
            rows: 0,
        })
    }

    pub fn record(
        &mut self,
        report: &VoxelMaterialStepReport,
        walls: &[CutCellWall],
        loads: &[CutWallLoad],
        watts: Option<&[f64]>,
    ) -> Result<(), Box<dyn Error>> {
        if walls.is_empty() || walls.len() != loads.len() {
            return Err("expected one interval load per wall patch".into());
        }
        if self.with_work != watts.is_some() || watts.is_some_and(|w| w.len() != walls.len()) {
            return Err("unexpected number of patch power samples".into());
        }
        if let Some(power) = watts {
            let v = report.viscosity;
            check_power(power, v.dissipation, v.work_budget)?;
        }
        for (patch, (wall, load)) in walls.iter().zip(loads).enumerate() {
            let [x, y, z] = wall.centroid_m;
            let [ax, ay, az] = wall.area_vector_m2;
            let [tx, ty, tz] = load.shear_pa;
            let pressure = load.pressure_pa;
            let cell_pressure = load.cell_pressure_pa;
            if ![pressure, cell_pressure, tx, ty, tz]
                .into_iter()
                .all(f64::is_finite)
            {
                return Err("nonfinite interval wall load".into());
            }
            write!(
                self.csv,
                "{},{:e},{:e},{patch},{},{x:e},{y:e},{z:e},{ax:e},{ay:e},{az:e},{pressure:e},{cell_pressure:e},{tx:e},{ty:e},{tz:e}",
                report.generation, report.time, report.dt, wall.cell,
            )?;
            if let Some(power) = watts {
                write!(self.csv, ",{:e}", power[patch])?;
            }
            writeln!(self.csv, "{}", self.suffix)?;
            self.rows += 1;
        }
        Ok(())
    }

    pub fn finish(mut self) -> Result<u64, Box<dyn Error>> {
        self.csv.flush()?;
        Ok(self.rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn work_requires_a_distinct_uniform_open_export_and_explicit_viscosity() {
        let budget = "--budget-csv=budget";
        let work = "--patch-work-csv=work";
        let error = |grid: &str, options: &str| {
            let args = format!("cpu-mg 8 {grid} --inlet=.1 {options}");
            crate::run(args.split_whitespace().map(str::to_owned))
                .unwrap_err()
                .to_string()
        };
        let required = "--patch-work-csv requires uniform with --budget-csv";
        assert_eq!(error("uniform", work), required);
        assert_eq!(error("2", &format!("{budget} {work}")), required);
        for setting in [
            "--patch-work-csv=",
            "--patch-work-csv=a --patch-work-csv=b",
            "--patch-work-csv=a --patch-loads-csv=b",
            "--patch-loads-csv=a --patch-work-csv=b",
        ] {
            assert_eq!(
                error("uniform", &format!("{budget} {setting}")),
                "set --patch-loads-csv or --patch-work-csv once with a file path"
            );
        }
        for flag in ["--wall-strips=2", "--edge-strips=2", "--tapered-strips=2"] {
            assert_eq!(
                error("uniform", &format!("{budget} {work} {flag}")),
                "--patch-work-csv requires explicit viscosity without wall strips"
            );
        }
        for path in [
            "--history-csv=work",
            "--wall-csv=work",
            "--schedule=work",
            "work",
        ] {
            assert_eq!(
                error("uniform", &format!("{budget} {work} {path}")),
                "use a distinct path for --patch-work-csv"
            );
        }
        assert_eq!(
            error("uniform", &format!("{work} --budget-csv=work")),
            "use a distinct path for --patch-work-csv"
        );
        for flag in [
            "--viscous-csv",
            "--pressure-response-csv",
            "--pressure-balance-csv",
        ] {
            assert_eq!(
                error("uniform", &format!("{budget} {work} {flag}=work")),
                format!("use a distinct path for {flag}")
            );
        }
    }

    #[test]
    fn replay_adds_interval_power_without_changing_loads_or_momentum() {
        let dir = std::env::temp_dir().join(format!("rheon-patch-work-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = |name: &str| dir.join(name).display().to_string();
        for method in ["", "--planar-traction", "--averaged-traction"] {
            let args = format!(
                "cpu-mg 8 uniform --inlet=.1 --ramp-s=.001 --integrated-inlet --end-time=.002 {method}"
            );
            let run = |options: &[String]| {
                crate::run(
                    args.split_whitespace()
                        .map(str::to_owned)
                        .chain(options.iter().cloned()),
                )
                .unwrap();
            };
            run(&[
                "--steps=2".to_owned(),
                format!("--history-csv={}", path("history")),
                format!("--budget-csv={}", path("budget")),
                format!("--patch-loads-csv={}", path("loads")),
            ]);
            run(&[
                format!("--schedule={}", path("history")),
                format!("--budget-csv={}", path("repeated")),
                format!("--patch-work-csv={}", path("work")),
                format!("--viscous-csv={}", path("energy")),
            ]);
            let read = |name: &str| {
                let text = fs::read_to_string(dir.join(name)).unwrap();
                fs::remove_file(dir.join(name)).unwrap();
                text
            };
            assert_eq!(read("budget"), read("repeated"));
            fs::remove_file(dir.join("history")).unwrap();
            let loads = read("loads");
            let work = read("work");
            let mut recorded = work.lines();
            assert_eq!(
                recorded.next().unwrap(),
                format!("{HEADER},shear_dissipation_w")
            );
            let mut totals = [0.; 2];
            for row in loads.lines().skip(1) {
                let (load, power) = recorded.next().unwrap().rsplit_once(',').unwrap();
                assert_eq!(load, row);
                let power = power.parse::<f64>().unwrap();
                assert!(power.is_finite() && power >= 0.);
                let step = load.split(',').next().unwrap().parse::<usize>().unwrap();
                totals[step - 1] += power;
            }
            assert!(recorded.next().is_none());
            // The integrated inlet projects a nonzero interval-mean speed
            // before transport and viscosity even on the first step.
            assert!(totals.iter().all(|w| *w > 0.));
            let energy = read("energy");
            let mut rows = energy.lines().skip(1);
            for total in totals {
                let interval = rows.next().unwrap().split(',').collect::<Vec<_>>();
                let loss = interval[9].parse::<f64>().unwrap();
                let budget = interval[12].parse::<f64>().unwrap();
                assert!(total <= loss + budget);
            }
            assert!(rows.next().is_none());
        }
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn patch_rows_follow_wall_order_and_recover_each_interval_force() {
        let dir = std::env::temp_dir().join(format!("rheon-patch-loads-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("patch loads.csv");
        let ledger = dir.join("budget.csv");
        let wall = dir.join("walls.csv");
        let args = "cpu-mg 8 uniform --inlet=.1 --ramp-s=.001 --steps=2 --end-time=.002";
        crate::run(args.split_whitespace().map(str::to_owned).chain([
            format!("--patch-loads-csv={}", path.display()),
            format!("--budget-csv={}", ledger.display()),
            format!("--wall-csv={}", wall.display()),
        ]))
        .unwrap();
        let samples = fs::read_to_string(&path).unwrap();
        let totals = fs::read_to_string(&ledger).unwrap();
        let geometry = fs::read_to_string(&wall).unwrap();
        assert!(PatchCsv::new(path.clone(), WallMethod::Full, false).is_err());
        assert_eq!(samples, fs::read_to_string(&path).unwrap());
        for file in [path, ledger, wall] {
            fs::remove_file(file).unwrap();
        }
        fs::remove_dir(dir).unwrap();

        let mut rows = samples.lines();
        assert_eq!(rows.next(), Some(HEADER));
        assert_eq!(totals.lines().count(), 3);
        assert!(geometry.lines().count() > 1);
        let numbers = |line: &str, count: usize| {
            line.split(',')
                .take(count)
                .map(|v| v.parse::<f64>().unwrap())
                .collect::<Vec<_>>()
        };
        for (step, line) in totals.lines().skip(1).enumerate() {
            let budget = numbers(line, 12);
            let mut pressure = 0.;
            let mut shear = 0.;
            let mut reconstructed = false;
            for (patch, reference) in geometry.lines().skip(1).enumerate() {
                let point = numbers(reference, 10);
                let row = numbers(rows.next().unwrap(), usize::MAX);
                assert_eq!(row.len(), 16);
                assert!(row.iter().all(|v| v.is_finite()));
                assert_eq!(row[0], (step + 1) as f64);
                assert_eq!(row[..3], budget[..3]);
                assert_eq!(row[3], patch as f64);
                assert_eq!(row[3..8], point[1..6]);
                for d in 0..3 {
                    assert!((row[8 + d] - point[6 + d] * point[9]).abs() < 1e-16);
                }
                pressure -= row[11] * row[8];
                shear += row[13] * point[9];
                reconstructed |= row[11] != row[12];
                if step == 0 {
                    // Explicit viscosity saw rest, even though pressure
                    // accelerated the fluid by the end of this interval.
                    assert_eq!(row[13..], [0.; 3]);
                }
            }
            assert!(reconstructed);
            assert!((pressure - budget[10]).abs() < 1e-12);
            assert!((shear - budget[11]).abs() < 1e-15);
            if step == 1 {
                assert!(shear > 0.);
            }
        }
        assert!(rows.next().is_none());
    }
}
