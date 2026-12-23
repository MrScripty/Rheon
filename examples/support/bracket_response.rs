//! Accepted +X pressure force on upstream patches or the full momentum reaction.
//! Prior through inlet are grouped by velocity component. Strip terms are
//! part of viscosity, grouped instead by wall-normal axis.
use super::{WallMethod, bracket_footprint::Footprint};
use rheon::voxel_material::{VoxelMaterialState, VoxelMaterialStepReport, WallStripRegion};
use std::{
    error::Error,
    fs::File,
    io::{self, BufWriter, Write},
    path::PathBuf,
};

const HEADER: &str = concat!(
    "step,time_s,dt_s,edge,offset_x_cells,offset_y_cells,offset_z_cells,wall_method,wall_strips,",
    "patches,force_n,cell_force_n,prescribed_n,residual_n,",
    "prior_x_n,prior_y_n,prior_z_n,transport_x_n,transport_y_n,transport_z_n,",
    "viscosity_x_n,viscosity_y_n,viscosity_z_n,forcing_x_n,forcing_y_n,forcing_z_n,",
    "inlet_x_n,inlet_y_n,inlet_z_n,strip_x_n,strip_y_n,strip_z_n,",
    "strip_wall_x_n,strip_wall_y_n,strip_wall_z_n,fallback_x_n,fallback_y_n,fallback_z_n,oblique_n"
);

const REGIONS_HEADER: &str = concat!(
    "step,time_s,dt_s,edge,offset_x_cells,offset_y_cells,offset_z_cells,wall_method,wall_strips,",
    "normal,region,area_m2,shear_x_n,shear_y_n,shear_z_n,pressure_n"
);

pub enum Target {
    Upstream(Option<PathBuf>),
    Balance,
}

pub struct WallSettings {
    pub method: WallMethod,
    pub strip_depth_m: Option<f64>,
    pub forcing: bool,
    pub core: Option<Footprint>,
}

pub struct ResponseCsv {
    applied: bool,
    csv: BufWriter<File>,
    placement: String,
    regions: Option<BufWriter<File>>,
    region_rows: usize,
}

impl ResponseCsv {
    pub fn new(
        path: PathBuf,
        edge: u64,
        [x, y, z]: [f64; 3],
        WallSettings {
            method,
            strip_depth_m,
            forcing,
            core,
        }: WallSettings,
        target: Target,
    ) -> io::Result<Self> {
        let mut label = method.label().to_owned();
        if forcing {
            label.push_str("-forced");
        }
        if let Some(depth) = strip_depth_m {
            label.push_str(&format!("@{depth}"));
        }
        if let Some(mask) = core {
            label.push_str("#core=");
            label.push_str(&mask.label());
        }
        let strips = method.strip_count().unwrap_or(0);
        let mut csv = BufWriter::new(File::create_new(path)?);
        let (applied, regions) = match target {
            Target::Upstream(path) => (false, path),
            Target::Balance => (true, None),
        };
        let mut regions = regions
            .map(File::create_new)
            .transpose()?
            .map(BufWriter::new);
        write!(csv, "{HEADER}")?;
        if applied {
            for group in ["total", "refined", "mixed", "unrefined"] {
                write!(
                    csv,
                    ",{group}_patches,{group}_area_m2,{group}_quadratic_area_m2"
                )?;
                for method in ["cell", "linear", "quadratic", "applied"] {
                    for axis in ["x", "y", "z"] {
                        write!(csv, ",{group}_{method}_{axis}_n")?;
                    }
                }
            }
        }
        writeln!(csv)?;
        if let Some(output) = &mut regions {
            writeln!(output, "{REGIONS_HEADER}")?;
        }
        Ok(Self {
            applied,
            csv,
            placement: format!("{edge},{x:e},{y:e},{z:e},{label},{strips}"),
            regions,
            region_rows: 0,
        })
    }

    pub fn record(
        &mut self,
        report: &VoxelMaterialStepReport,
        state: &VoxelMaterialState,
        audit: Option<&[[WallStripRegion; 5]; 3]>,
    ) -> Result<(), Box<dyn Error>> {
        let r = report
            .pressure_response
            .as_ref()
            .ok_or("missing cut pressure response")?;
        if self.applied != r.applied {
            return Err("pressure response target changed".into());
        }
        let forces = [r.force_n, r.cell_force_n, r.prescribed_n, r.residual_n];
        let groups = [
            r.prior_n,
            r.transport_n,
            r.viscosity_n,
            r.forcing_n,
            r.inlet_n,
            r.strip_n,
            r.strip_wall_n,
            r.fallback_n,
        ];
        let values = forces
            .into_iter()
            .chain(groups.into_iter().flatten())
            .chain([r.oblique_n]);
        if !values.clone().all(f64::is_finite) {
            return Err("nonfinite cut pressure response".into());
        }
        if let Some(output) = &mut self.regions {
            let audit = audit.ok_or("missing wall strip audit")?;
            for (normal, regions) in ["x", "y", "z"].into_iter().zip(audit) {
                let labels = ["refined", "edge", "margin", "conflict", "other"];
                for (region, load) in labels.into_iter().zip(regions) {
                    let [x, y, z] = load.shear_n;
                    let area = load.area_m2;
                    let pressure = load.pressure_n;
                    if area < 0. || ![area, x, y, z, pressure].into_iter().all(f64::is_finite) {
                        return Err("invalid wall strip region load".into());
                    }
                    writeln!(
                        output,
                        "{},{:e},{:e},{},{normal},{region},{area:e},{x:e},{y:e},{z:e},{pressure:e}",
                        report.generation, report.time, report.dt, self.placement
                    )?;
                    self.region_rows += 1;
                }
            }
        }
        write!(
            self.csv,
            "{},{:e},{:e},{},{}",
            report.generation, report.time, report.dt, self.placement, r.patches
        )?;
        for value in values {
            write!(self.csv, ",{value:e}")?;
        }
        if self.applied {
            let pressure = state.pressure().ok_or("missing accepted pressure field")?;
            let b = state.cut_pressure_balance_for(pressure)?;
            for group in [b.total, b.refined, b.mixed, b.unrefined] {
                write!(
                    self.csv,
                    ",{},{:e},{:e}",
                    group.patches, group.area_m2, group.quadratic_area_m2
                )?;
                for vector in [
                    group.cell_n,
                    group.linear_n,
                    group.quadratic_n,
                    group.applied_n,
                ] {
                    for value in vector {
                        write!(self.csv, ",{value:e}")?;
                    }
                }
            }
        }
        writeln!(self.csv)?;
        Ok(())
    }

    pub fn finish(mut self) -> io::Result<usize> {
        self.csv.flush()?;
        if let Some(mut output) = self.regions {
            output.flush()?;
        }
        Ok(self.region_rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn only_uniform_grids_on_wide_hosts_can_exceed_128_cells_per_axis() {
        // Exercise the admission rule without allocating either large grid.
        for nested in [false, true] {
            assert!(crate::payload_limit(7, nested).is_err());
            for n in [8, 128] {
                assert_eq!(crate::payload_limit(n, nested).unwrap(), 2_usize << 30);
            }
            for n in [129, 256] {
                let limit = crate::payload_limit(n, nested);
                if !nested && usize::BITS >= 64 {
                    assert_eq!(limit.unwrap() as u64, 8_u64 << 30);
                } else {
                    assert!(limit.is_err());
                }
            }
            assert!(crate::payload_limit(257, nested).is_err());
        }
    }

    #[test]
    fn pressure_balance_requires_a_uniform_inlet_budget_and_its_own_path() {
        for flags in [
            "2 --inlet=.1 --budget-csv=b --pressure-balance-csv=x",
            "uniform --budget-csv=b --pressure-balance-csv=x",
            "uniform --inlet=.1 --pressure-balance-csv=x",
            "uniform --inlet=.1 --budget-csv=b --pressure-balance-csv=",
            "uniform --inlet=.1 --budget-csv=x --pressure-balance-csv=x",
        ] {
            let command = format!("cpu-mg 16 {flags}");
            let err = crate::run(command.split_whitespace().map(str::to_owned)).unwrap_err();
            assert!(
                err.to_string().contains("--pressure-balance-csv"),
                "{command} gave {err}"
            );
        }
        for extra in [
            "--pressure-balance-csv=y",
            "--pressure-response-csv=y",
            "--wall-regions-csv=y --edge-strips=4",
            "--history-csv=x",
            "--patch-loads-csv=x",
            "--viscous-csv=x",
            "--wall-units-csv=x",
            "--schedule=x",
            "x",
        ] {
            let command = format!(
                "cpu-mg 16 uniform --inlet=.1 --budget-csv=b --pressure-balance-csv=x {extra}"
            );
            let err = crate::run(command.split_whitespace().map(str::to_owned)).unwrap_err();
            assert!(
                err.to_string().contains("--pressure-balance-csv"),
                "{command} gave {err}"
            );
        }
    }

    #[test]
    fn forced_pressure_balance_matches_the_accepted_momentum_budget() {
        let dir =
            std::env::temp_dir().join(format!("rheon-pressure-balance-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let output = dir.join("balance.csv");
        let budget = dir.join("budget.csv");
        let run = |ledger: &std::path::Path| {
            let command = "cpu-mg 16 uniform --steps=2 --end-time=.002 --inlet=.1 --ramp-s=.001 \
                           --integrated-inlet --translate-cells=.25,-.25,0 --edge-strips=4 \
                           --strip-depth-m=.025 --strip-forcing";
            crate::run(command.split_whitespace().map(str::to_owned).chain([
                format!("--budget-csv={}", ledger.display()),
                format!("--pressure-balance-csv={}", output.display()),
            ]))
        };
        run(&budget).unwrap();
        let text = fs::read_to_string(&output).unwrap();
        let ledger = fs::read_to_string(&budget).unwrap();
        // Use a fresh budget so that only the existing balance blocks the retry.
        let err = run(&dir.join("retry.csv")).unwrap_err();
        assert_eq!(
            err.downcast_ref::<io::Error>().unwrap().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert!(!dir.join("retry.csv").exists());
        assert_eq!(fs::read_to_string(&output).unwrap(), text);
        fs::remove_dir_all(dir).unwrap();

        let fields = [
            "patches",
            "area_m2",
            "quadratic_area_m2",
            "cell_x_n",
            "cell_y_n",
            "cell_z_n",
            "linear_x_n",
            "linear_y_n",
            "linear_z_n",
            "quadratic_x_n",
            "quadratic_y_n",
            "quadratic_z_n",
            "applied_x_n",
            "applied_y_n",
            "applied_z_n",
        ];
        let mut header = HEADER.to_owned();
        for group in ["total", "refined", "mixed", "unrefined"] {
            for field in fields {
                header.push_str(&format!(",{group}_{field}"));
            }
        }
        let mut rows = text.lines();
        let mut budget_rows = ledger.lines();
        assert_eq!(rows.next(), Some(header.as_str()));
        let labels = budget_rows.next().unwrap();
        let close = |a: f64, b: f64| assert!((a - b).abs() < 1e-10, "{a:e} vs {b:e}");
        for step in 1..=2 {
            let row: Vec<_> = rows.next().unwrap().split(',').collect();
            let audit: Vec<_> = budget_rows.next().unwrap().split(',').collect();
            assert_eq!(row.len(), 99);
            assert_eq!(row[..3], audit[..3]);
            assert_eq!(row[7..9], ["edge-strip-forced@0.025", "4"]);
            let number = |key: &str| {
                let i = header.split(',').position(|name| name == key).unwrap();
                row[i].parse::<f64>().unwrap()
            };
            let budget = |key: &str| {
                let i = labels.split(',').position(|name| name == key).unwrap();
                audit[i].parse::<f64>().unwrap()
            };
            assert_eq!(number("step"), step as f64);
            assert_eq!(number("time_s"), step as f64 * 0.001);
            assert_eq!(number("dt_s"), 0.001);
            assert_eq!(number("inlet_x_n") != 0., step == 1);
            assert!(number("residual_n").abs() < 1e-7);
            assert_eq!(number("patches"), number("total_patches"));
            assert!(number("refined_area_m2") > 0.);
            for field in fields {
                let regions = ["refined", "mixed", "unrefined"]
                    .map(|group| number(&format!("{group}_{field}")));
                close(number(&format!("total_{field}")), regions.into_iter().sum());
            }
            close(number("cell_force_n"), number("total_cell_x_n"));
            close(number("total_linear_x_n"), budget("pressure_x_n"));
            close(number("force_n"), number("total_applied_x_n"));
            close(
                number("force_n"),
                (budget("solid_pressure_x_ns") - budget("pressure_discretization_x_ns"))
                    / number("dt_s"),
            );
        }
        assert_eq!(rows.next(), None);
        assert_eq!(budget_rows.next(), None);
    }

    #[test]
    fn require_a_uniform_inlet_and_an_exclusive_export_path() {
        for args in [
            "uniform --pressure-response-csv=x",
            "2 --inlet=.1 --pressure-response-csv=x",
            "uniform --inlet=.1 --pressure-response-csv=",
            "uniform --inlet=.1 --pressure-response-csv=x --pressure-response-csv=y",
            "uniform --inlet=.1 --pressure-response-csv=x --history-csv=x",
            "uniform --inlet=.1 --pressure-response-csv=x --budget-csv=x",
            "uniform --inlet=.1 --pressure-response-csv=x --budget-csv=y --patch-loads-csv=x",
            "uniform --inlet=.1 --pressure-response-csv=x --viscous-csv=x",
            "uniform --inlet=.1 --pressure-response-csv=x --wall-units-csv=x",
            "uniform --inlet=.1 --pressure-response-csv=x --schedule=x",
            "uniform --inlet=.1 --pressure-response-csv=x x",
        ] {
            let args = format!("cpu-mg 16 {args}");
            let err = crate::run(args.split_whitespace().map(str::to_owned)).unwrap_err();
            assert!(
                err.to_string().contains("--pressure-response-csv"),
                "{args} gave {err}"
            );
        }
    }

    #[test]
    fn regions_require_a_strip_response_and_a_new_distinct_file() {
        for args in [
            "--wall-strips=4",
            "--pressure-response-csv=r",
            "--pressure-response-csv=r --planar-traction",
            "--pressure-response-csv=x --edge-strips=4",
            "--pressure-response-csv=r --edge-strips=4 --wall-regions-csv=",
            "--pressure-response-csv=r --edge-strips=4 --wall-regions-csv=y",
            "--pressure-response-csv=r --wall-strips=4 --history-csv=x",
            "--pressure-response-csv=r --wall-strips=4 --budget-csv=x",
            "--pressure-response-csv=r --wall-strips=4 --budget-csv=y --patch-loads-csv=x",
            "--pressure-response-csv=r --edge-strips=4 --viscous-csv=x",
            "--pressure-response-csv=r --edge-strips=4 --wall-units-csv=x",
            "--pressure-response-csv=r --edge-strips=4 --schedule=x",
            "--pressure-response-csv=r --edge-strips=4 x",
        ] {
            let command = format!("cpu-mg 16 uniform --inlet=.1 --wall-regions-csv=x {args}");
            let err = crate::run(command.split_whitespace().map(str::to_owned)).unwrap_err();
            assert!(
                err.to_string().contains("--wall-regions-csv"),
                "{args} gave {err}"
            );
        }
        let dir = std::env::temp_dir().join(format!("rheon-regions-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("regions.csv");
        fs::write(&path, "keep").unwrap();
        let result = ResponseCsv::new(
            dir.join("response.csv"),
            16,
            [0.; 3],
            WallSettings {
                method: WallMethod::EdgeStrips(4),
                strip_depth_m: None,
                forcing: false,
                core: None,
            },
            Target::Upstream(Some(path.clone())),
        );
        assert!(matches!(result, Err(e) if e.kind() == io::ErrorKind::AlreadyExists));
        assert_eq!(fs::read_to_string(path).unwrap(), "keep");
        fs::remove_dir_all(dir).unwrap();
    }

    fn upstream(patches: &str, step: &str) -> (usize, f64, f64) {
        let mut count = 0;
        let mut force = 0.;
        let mut centre = 0.;
        for line in patches.lines().skip(1) {
            let row: Vec<_> = line.split(',').collect();
            let ax: f64 = row[8].parse().unwrap();
            if row[0] == step && ax < 0. {
                force -= ax * row[11].parse::<f64>().unwrap();
                centre -= ax * row[12].parse::<f64>().unwrap();
                count += 1;
            }
        }
        (count, force, centre)
    }

    fn check_regions(text: &str, response: &str, patches: &str) -> f64 {
        let mut lines = text.lines();
        let mut refined_area = 0.;
        assert_eq!(lines.next(), Some(REGIONS_HEADER));
        for line in response.lines().skip(1) {
            let fields: Vec<_> = line.split(',').collect();
            for (d, normal) in ["x", "y", "z"].into_iter().enumerate() {
                let mut pressure = [0.; 2];
                let mut area = 0.;
                let mut shear = [0.; 3];
                for name in ["refined", "edge", "margin", "conflict", "other"] {
                    let row: Vec<_> = lines.next().unwrap().split(',').collect();
                    assert_eq!(row.len(), 16);
                    assert_eq!(row[..9], fields[..9]);
                    assert_eq!(row[9..11], [normal, name]);
                    let number = |j: usize| row[j].parse::<f64>().unwrap();
                    assert!(number(11) >= 0.);
                    area += number(11);
                    if fields[0] == "1" && name == "refined" {
                        refined_area += number(11);
                    }
                    for (c, total) in shear.iter_mut().enumerate() {
                        *total += number(12 + c);
                    }
                    pressure[usize::from(name != "refined")] += number(15);
                }
                for (j, p) in pressure.into_iter().enumerate() {
                    let expected: f64 = fields[32 + d + 3 * j].parse().unwrap();
                    assert!((p - expected).abs() < 1e-11, "normal {normal}, group {j}");
                }
                for patch in patches.lines().skip(1) {
                    let row: Vec<_> = patch.split(',').collect();
                    if row[0] == fields[0] {
                        let projected = row[8 + d].parse::<f64>().unwrap().abs();
                        // The two tangential components have separate footprints.
                        area -= 2. * projected;
                        for (c, total) in shear.iter_mut().enumerate() {
                            *total -= projected * row[13 + c].parse::<f64>().unwrap();
                        }
                    }
                }
                assert!(area.abs() < 1e-11, "normal {normal}, area {area}");
                assert!(
                    shear.iter().all(|v| v.abs() < 1e-11),
                    "normal {normal}, shear {shear:?}"
                );
            }
        }
        assert_eq!(lines.next(), None);
        refined_area
    }

    #[test]
    fn physical_depth_changes_strip_loads_without_changing_coverage() {
        let dir = std::env::temp_dir().join(format!("rheon-depth-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let response = dir.join("response.csv");
        let regions = dir.join("regions.csv");
        let viscous = dir.join("viscous.csv");
        let sample = |flags: &str, label: &str| {
            let args = format!(
                "cpu-mg 16 uniform --steps=1 --end-time=.001 --inlet=.1 --ramp-s=.001 \
                 --integrated-inlet --translate-cells=.25,-.25,0 {flags}"
            );
            crate::run(args.split_whitespace().map(str::to_owned).chain([
                format!("--pressure-response-csv={}", response.display()),
                format!("--wall-regions-csv={}", regions.display()),
                format!("--viscous-csv={}", viscous.display()),
            ]))
            .unwrap();
            let pressures = fs::read_to_string(&response).unwrap();
            let line = pressures.lines().nth(1).unwrap();
            let fields: Vec<_> = line.split(',').collect();
            assert_eq!(fields[7..9], [label, "4"]);
            let mut area = Vec::new();
            let mut shear = 0.;
            for region in fs::read_to_string(&regions).unwrap().lines().skip(1) {
                let row: Vec<_> = region.split(',').collect();
                assert_eq!(row[..9], fields[..9]);
                area.push(row[11].parse::<f64>().unwrap());
                if row[10] == "refined" {
                    shear += row[12].parse::<f64>().unwrap();
                }
            }
            assert_eq!(area.len(), 15);
            fs::remove_file(&response).unwrap();
            fs::remove_file(&regions).unwrap();
            let text = fs::read_to_string(&viscous).unwrap();
            let mut lines = text.lines();
            let header = lines.next().unwrap();
            let row: Vec<_> = lines.next().unwrap().split(',').collect();
            let forced = label.contains("-forced");
            assert_eq!(
                header.ends_with(",strip_source_work_j,strip_reset_work_j"),
                forced
            );
            assert_eq!(row.len(), if forced { 21 } else { 19 });
            if forced {
                for item in &row[19..] {
                    let joules = item.parse::<f64>().unwrap();
                    assert!(joules.is_finite() && joules != 0.);
                }
            }
            fs::remove_file(&viscous).unwrap();
            (area, shear)
        };
        for (option, label) in [
            ("--wall-strips=4", "strip"),
            ("--edge-strips=4", "edge-strip"),
        ] {
            let (area, standard) = sample(option, label);
            let (shallow_area, shallow) = sample(
                &format!("--strip-depth-m=1.25e-2 {option}"),
                &format!("{label}@0.0125"),
            );
            let (deep_area, deep) = sample(
                &format!("{option} --strip-depth-m=.025000"),
                &format!("{label}@0.025"),
            );
            let (forced_area, forced) = sample(
                &format!("--strip-forcing {option} --strip-depth-m=.025"),
                &format!("{label}-forced@0.025"),
            );
            let (full_area, full) = sample(
                &format!("{option} --strip-forcing"),
                &format!("{label}-forced"),
            );
            assert_eq!(area, forced_area);
            assert_eq!(area, full_area);
            assert!((forced - deep).abs() > 1e-12 && (full - standard).abs() > 1e-12);
            assert_eq!(area, shallow_area);
            assert_eq!(area, deep_area);
            assert!((shallow - deep).abs() > 1e-12 && (shallow - standard).abs() > 1e-12);
        }
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn compare_accepted_response_to_upstream_pressure_integrals_and_stage_sum() {
        let dir = std::env::temp_dir().join(format!("rheon-response-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let response = dir.join("response.csv");
        let budget = dir.join("budget.csv");
        let patches = dir.join("patches.csv");
        let regions = dir.join("regions.csv");
        let mut standard_area = None;
        for (flag, method, split) in [
            ("", "full-cell", "0"),
            ("--planar-traction", "planar", "0"),
            ("--wall-strips=4", "strip", "4"),
            ("--edge-strips=4", "edge-strip", "4"),
        ] {
            let command = format!(
                "cpu-mg 16 uniform --steps=2 --end-time=.002 --inlet=.1 --ramp-s=.001 \
                 --integrated-inlet --translate-cells=.25,-.25,0 {flag}"
            );
            let mut args: Vec<_> = command.split_whitespace().map(str::to_owned).collect();
            args.push(format!("--pressure-response-csv={}", response.display()));
            if split != "0" {
                args.push(format!("--wall-regions-csv={}", regions.display()));
            }
            // The ordinary step path must report a response without either ledger.
            if method != "planar" {
                args.push(format!("--budget-csv={}", budget.display()));
                args.push(format!("--patch-loads-csv={}", patches.display()));
            }
            crate::run(args.into_iter()).unwrap();
            let text = fs::read_to_string(&response).unwrap();
            let loads = (method != "planar").then(|| fs::read_to_string(&patches).unwrap());
            assert!(
                ResponseCsv::new(
                    response.clone(),
                    16,
                    [0.; 3],
                    WallSettings {
                        method: WallMethod::Full,
                        strip_depth_m: None,
                        forcing: false,
                        core: None
                    },
                    Target::Upstream(None)
                )
                .is_err()
            );
            assert_eq!(text, fs::read_to_string(&response).unwrap());
            assert_eq!(text.lines().next(), Some(HEADER));
            assert_eq!(text.lines().count(), 3);
            for (i, line) in text.lines().skip(1).enumerate() {
                let row: Vec<_> = line.split(',').collect();
                let number = |j: usize| row[j].parse::<f64>().unwrap();
                assert_eq!(row.len(), 39);
                assert_eq!(number(0), (i + 1) as f64);
                assert_eq!(number(1), (i + 1) as f64 * 0.001);
                assert_eq!(number(2), 0.001);
                assert_eq!(
                    [number(3), number(4), number(5), number(6)],
                    [16., 0.25, -0.25, 0.]
                );
                assert_eq!(row[7..9], [method, split]);
                assert!(number(9) > 0.);
                assert!((9..39).all(|j| number(j).is_finite()));
                if let Some(loads) = &loads {
                    let (count, force, cell_force) = upstream(loads, row[0]);
                    assert_eq!(number(9), count as f64);
                    assert!((number(10) - force).abs() < 1e-11);
                    assert!((number(11) - cell_force).abs() < 1e-11);
                }
                let stages = number(12) + number(13) + (14..29).map(number).sum::<f64>();
                assert!((number(10) - stages).abs() < 1e-11);
                // Acceleration ends after step one. The integrated ramp
                // already samples a moving flow in its viscous substep.
                assert_eq!(number(26) != 0., i == 0);
                assert_eq!([number(27), number(28)], [0.; 2]);
                let strip = (29..32).any(|j| number(j) != 0.);
                assert_eq!(strip, split != "0");
                assert_eq!((32..35).any(|j| number(j) != 0.), strip);
                assert!((35..38).any(|j| number(j) != 0.));
                assert_eq!(number(38), 0.);
            }
            if split != "0" {
                let refined_area = check_regions(
                    &fs::read_to_string(&regions).unwrap(),
                    &text,
                    loads.as_ref().unwrap(),
                );
                if method == "strip" {
                    standard_area = Some(refined_area);
                } else {
                    // Selecting edge strips must change the trial stencil.
                    assert!(refined_area > standard_area.unwrap());
                }
                fs::remove_file(&regions).unwrap();
            }
            fs::remove_file(&response).unwrap();
            if loads.is_some() {
                fs::remove_file(&budget).unwrap();
                fs::remove_file(&patches).unwrap();
            }
        }
        fs::remove_dir(dir).unwrap();
    }
}
