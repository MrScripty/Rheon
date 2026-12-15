//! Projected pressure contributions by source wall. Each row joins to
//! exactly one cut patch in the existing accepted interval export.
use super::bracket_footprint::Footprint;
use rheon::voxel_material::{
    VoxelMaterialSimulation as Simulation, VoxelMaterialStepReport as Report,
};
use std::{
    error::Error,
    fs::File,
    io::{self, BufWriter, Write},
    path::PathBuf,
};

const HEADER: &str = "step,time_s,dt_s,edge,core,columns,excluded,conflicts,patch,cell,fallback_n,wall_n,primary_n,transverse_n,normal_transverse_n";

pub struct SourceCsv {
    csv: BufWriter<File>,
    settings: String,
    rows: usize,
}

impl SourceCsv {
    pub fn new(
        path: PathBuf,
        edge: u64,
        core: Option<Footprint>,
        run: &Simulation,
    ) -> io::Result<Self> {
        let mut csv = BufWriter::new(File::create_new(path)?);
        writeln!(csv, "{HEADER}")?;
        let settings = format!(
            "{edge},{},{},{},{}",
            core.map_or_else(|| "full".to_owned(), Footprint::label),
            run.wall_strip_columns(),
            run.wall_strip_excluded(),
            run.wall_strip_conflicts()
        );
        Ok(Self {
            csv,
            settings,
            rows: 0,
        })
    }

    pub fn record(&mut self, report: &Report, run: &Simulation) -> Result<(), Box<dyn Error>> {
        let sources = run
            .wall_source_audit()
            .ok_or("missing source pressure response")?;
        let walls = run
            .state()
            .cut_cell_geometry()
            .ok_or("missing cut geometry")?
            .walls();
        let response = report
            .pressure_response
            .as_ref()
            .ok_or("missing pressure response")?;
        if !response.applied || walls.len() != sources.len() || walls.len() != response.patches {
            return Err("expected a whole-solid pressure response for each source patch".into());
        }
        for (i, (wall, row)) in walls.iter().zip(sources).enumerate() {
            let axis = wall
                .area_vector_m2
                .iter()
                .position(|&v| v != 0.)
                .ok_or("missing wall normal")?;
            writeln!(
                self.csv,
                "{},{:e},{:e},{},{i},{},{:e},{:e},{:e},{:e},{:e}",
                report.generation,
                report.time,
                report.dt,
                self.settings,
                wall.cell,
                row.fallback_n,
                row.wall_n,
                row.primary_n,
                row.transverse_n,
                response.strip_transverse_n[axis]
            )?;
            self.rows += 1;
        }
        Ok(())
    }

    pub fn finish(mut self) -> io::Result<usize> {
        self.csv.flush()?;
        Ok(self.rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn core_requires_the_centred_bracket_and_physical_edge_strips() {
        for args in [
            "64 uniform --edge-strips=4",
            "64 uniform --wall-strips=4 --strip-depth-m=.01",
            "48 uniform --edge-strips=4 --strip-depth-m=.01",
            "64 uniform --edge-strips=4 --strip-depth-m=.01 custom.obj",
            "64 uniform --edge-strips=4 --strip-depth-m=.01 --translate-cells=0,.25,0",
            "64 uniform --edge-strips=4 --strip-depth-m=.01 --strip-core=inner",
            "64 uniform --edge-strips=4 --strip-depth-m=.01 --strip-core=unknown",
        ] {
            let command = format!("cpu-mg {args} --strip-core=tip");
            let e = crate::run(command.split_whitespace().map(str::to_owned)).unwrap_err();
            assert!(e.to_string().contains("--strip-core"), "{command} gave {e}");
        }
    }

    #[test]
    fn outer_count_requires_a_core_and_fewer_subdivisions() {
        for flags in [
            "--outer-strips=2",
            "--strip-core=tip --outer-strips=1",
            "--strip-core=tip --outer-strips=4",
            "--strip-core=tip --outer-strips=5",
            "--strip-core=tip --outer-strips=two",
            "--strip-core=tip --outer-strips=2 --outer-strips=3",
        ] {
            let command = format!("cpu-mg 32 uniform --edge-strips=4 --strip-depth-m=.01 {flags}");
            let e = crate::run(command.split_whitespace().map(str::to_owned)).unwrap_err();
            assert!(
                e.to_string().contains("--outer-strips"),
                "{command} gave {e}"
            );
        }
    }

    #[test]
    fn first_layers_require_a_grade_and_fit_inside_its_lower_count() {
        for flags in [
            "--first-layers=1",
            "--outer-strips=2 --first-layers=0",
            "--outer-strips=2 --first-layers=3",
            "--outer-strips=2 --first-layers=two",
            "--outer-strips=2 --first-layers=2 --first-layers=1",
        ] {
            let command = format!(
                "cpu-mg 32 uniform --edge-strips=4 --strip-depth-m=.01 --strip-core=tip {flags}"
            );
            let e = crate::run(command.split_whitespace().map(str::to_owned)).unwrap_err();
            assert!(
                e.to_string().contains("--first-layers"),
                "{command} gave {e}"
            );
        }
    }

    #[test]
    fn sources_require_strips_an_applied_response_and_a_distinct_path() {
        for flags in [
            "--wall-strips=4",
            "--pressure-balance-csv=p",
            "--edge-strips=4 --pressure-response-csv=p",
            "--edge-strips=4 --pressure-balance-csv=x",
            "--edge-strips=4 --pressure-balance-csv=p --wall-sources-csv=",
            "--edge-strips=4 --pressure-balance-csv=p --wall-sources-csv=y",
            "--edge-strips=4 --pressure-balance-csv=p --patch-loads-csv=x",
            "--edge-strips=4 --pressure-balance-csv=p --wall-units-csv=x",
            "--edge-strips=4 --pressure-balance-csv=p --schedule=x",
        ] {
            let command =
                format!("cpu-mg 16 uniform --inlet=.1 --budget-csv=b --wall-sources-csv=x {flags}");
            let e = crate::run(command.split_whitespace().map(str::to_owned)).unwrap_err();
            assert!(
                e.to_string().contains("--wall-sources-csv"),
                "{command} gave {e}"
            );
        }
    }

    #[test]
    fn tip_source_rows_join_the_accepted_loads_and_close_each_normal_force() {
        check_tip(32, ["2292", "0", "108"], false);
    }

    #[test]
    #[ignore = "runs a 96³ CPU projection and its adjoint"]
    fn tip_excludes_a_single_row_of_columns_at_96_cells_per_metre() {
        // The tip loses one row of 42 full cells, hence 42 links
        // into the interior and 41 along the omitted row.
        check_tip(96, ["23477", "83", "332"], false);
    }

    #[test]
    #[ignore = "runs a 96³ CPU projection with a lower resolution strip on the tip"]
    fn graded_tip_retains_every_column_and_labels_the_resolution() {
        check_tip(96, ["23560", "0", "332"], true);
    }

    fn check_tip(n: usize, counts: [&str; 3], graded: bool) {
        let outer = if graded { "--outer-strips=2" } else { "" };
        let label = if graded { "tip#outer=2" } else { "tip" };
        let dir = std::env::temp_dir().join(format!(
            "rheon-wall-sources-{n}-{graded}-{}",
            std::process::id()
        ));
        fs::create_dir(&dir).unwrap();
        let sources = dir.join("sources.csv");
        let balance = dir.join("balance.csv");
        let loads = dir.join("patches.csv");
        let budget = dir.join("budget.csv");
        let run = || {
            let args = format!(
                "cpu-mg {n} uniform --steps=1 --end-time=.001 --inlet=.1 --ramp-s=.001 \
                        --integrated-inlet --edge-strips=4 --strip-depth-m=.01 --strip-forcing \
                        --strip-core=tip {outer}"
            );
            crate::run(args.split_whitespace().map(str::to_owned).chain([
                format!("--wall-sources-csv={}", sources.display()),
                format!("--pressure-balance-csv={}", balance.display()),
                format!("--patch-loads-csv={}", loads.display()),
                format!("--budget-csv={}", budget.display()),
            ]))
        };
        fs::write(&sources, "keep").unwrap();
        let error = run().unwrap_err();
        assert_eq!(
            error.downcast_ref::<io::Error>().unwrap().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read_to_string(&sources).unwrap(), "keep");
        assert!(!budget.exists() && !loads.exists() && !balance.exists());
        fs::remove_file(&sources).unwrap();
        run().unwrap();
        let text = fs::read_to_string(sources).unwrap();
        let patches = fs::read_to_string(loads).unwrap();
        let response = fs::read_to_string(balance).unwrap();
        fs::remove_dir_all(dir).unwrap();

        let mut lines = text.lines();
        assert_eq!(
            lines.next(),
            Some(concat!(
                "step,time_s,dt_s,edge,core,columns,excluded,conflicts,patch,cell,",
                "fallback_n,wall_n,primary_n,transverse_n,normal_transverse_n"
            ))
        );
        assert_eq!(response.lines().count(), 2);
        let row: Vec<_> = response.lines().nth(1).unwrap().split(',').collect();
        assert_eq!(row[3].parse::<usize>().unwrap(), n);
        assert_eq!(row[7], format!("edge-strip-forced@0.01#core={label}"));
        assert_eq!(row[8], "4");
        let count = row[9].parse::<usize>().unwrap();
        assert_eq!(patches.lines().count(), count + 1);
        let mut totals = [[0.; 4]; 3];
        let mut transverse = [None; 3];
        for (i, patch) in patches.lines().skip(1).enumerate() {
            let p: Vec<_> = patch.split(',').collect();
            let source: Vec<_> = lines.next().unwrap().split(',').collect();
            assert_eq!(source.len(), 15);
            assert_eq!(source[..4], row[..4]);
            assert_eq!(source[4], label);
            assert_eq!(source[5..8], counts);
            assert_eq!(source[..3], p[..3]);
            assert_eq!(source[8].parse::<usize>().unwrap(), i);
            assert_eq!(source[8..10], p[3..5]);
            let d = p[8..11]
                .iter()
                .position(|x| x.parse::<f64>().unwrap() != 0.)
                .unwrap();
            for (sum, value) in totals[d].iter_mut().zip(&source[10..14]) {
                *sum += value.parse::<f64>().unwrap();
            }
            let total = source[14].parse::<f64>().unwrap();
            assert_eq!(*transverse[d].get_or_insert(total), total);
        }
        assert_eq!(lines.next(), None);
        let close = |x: f64, y: f64| assert!((x - y).abs() < 1e-11, "{x:e} vs {y:e}");
        for (d, [fallback, wall, primary, shared]) in totals.into_iter().enumerate() {
            let force = |i: usize| row[i + d].parse::<f64>().unwrap();
            close(fallback, force(35));
            close(wall, force(32));
            close(primary + shared, force(29));
            close(shared, transverse[d].unwrap());
        }
        assert!(totals.into_iter().flatten().any(|v| v.abs() > 1e-10));
    }
}
