//! Compare two pressure gradients in a sealed cut domain.
//! voxel_pressure_work cpu-mg|cuda-mg CELLS_PER_M [X_SHIFT_CELLS] [--gravity-split]
//! Audit the default CSV file with tools/pressure_work.py or use
//! tools/pressure_split.py for the gravity experiment.
#[path = "support/pressure_flow.rs"]
mod pressure_flow;
#[path = "support/pressure_split.rs"]
mod pressure_split;
#[path = "support/pressure_work.rs"]
mod pressure_work;
use pressure_work::{AXES, DT, GRADIENT, RHO, SOLID, compare, predictor};
#[path = "support/pressure_fixture.rs"]
mod pressure_fixture;
use pressure_fixture::{LIMIT, SETTINGS, fixture};
use rheon::voxel_material::{MaterialProjectionWorkspace as Projection, PressureBackend};
use std::{error::Error, io::Write};

const HEADER: &str = "backend,n,shift_cells,case,metric,axis,iterations,divergence_s_inv,pressure_rms_pa,speed_rms_m_s,speed_max_m_s,free_volume_m3,blocked_volume_m3,constrained_volume_m3,flux_volume_m3,free_force_n,free_power_w,divergence_power_w,boundary_power_w,defect_power_w,abs_defect_power_w,end_force_n,cell_force_n,linear_force_n,applied_force_n,exact_force_n,kinetic_change_j,correction_j";
type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn study(
    backend: &str,
    n: usize,
    shift_cells: f64,
    split: bool,
    mut out: impl Write,
) -> Result<()> {
    let solver = match backend {
        "cpu-mg" => PressureBackend::Multigrid,
        "cuda-mg" => PressureBackend::CudaMultigrid,
        _ => return Err("expected cpu-mg or cuda-mg".into()),
    };
    if !(16..=256).contains(&n) || !(-1.0..=1.0).contains(&shift_cells) {
        return Err("expected 16 through 256 voxels/m and at most one cell of translation".into());
    }
    let shift_m = shift_cells / n as f64;
    let owner = fixture(n, shift_m)?;
    let state = owner.state();
    let cut = state.cut_cell_geometry().ok_or("missing bracket")?;
    let mut workspace = Projection::new_with_backend(state, LIMIT, solver)?;
    if split {
        return pressure_split::run(backend, state, shift_cells, &mut workspace, out);
    }
    writeln!(out, "{HEADER}")?;
    for case in ["hydro", "flow", "matched"] {
        let target = pressure_flow::target(cut, shift_m, if case == "hydro" { 0. } else { DT });
        let input = predictor(cut, &target, case == "matched");
        let fields = input.each_ref().map(Vec::as_slice);
        for metric in ["standard", "adjoint"] {
            if case == "matched" && metric == "standard" {
                continue;
            }
            let standard = metric == "standard";
            let projected = if standard {
                workspace.project(state, fields, DT, SETTINGS, || false)?
            } else {
                workspace.project_cut_mass_adjoint(state, fields, DT, SETTINGS, || false)?
            };
            let p = projected.pressure();
            let velocity = AXES.map(|a| projected.velocity(a));
            let work = if standard {
                state.cut_pressure_work_for(p, velocity)?
            } else {
                state.cut_mass_adjoint_work_for(p, velocity)?
            };
            let report = projected.report();
            let load = state.cut_pressure_balance_for(p)?.total;
            let check = compare(cut, &target, &input, &projected, GRADIENT);
            for (d, axis) in ["x", "y", "z"].into_iter().enumerate() {
                let applied = if standard {
                    load.applied_n[d]
                } else {
                    load.cell_n[d]
                };
                let values = [
                    report.actual_divergence_max,
                    check.pressure_rms,
                    check.speed_rms,
                    check.speed_max,
                    work.free_volume_m3[d],
                    work.blocked_volume_m3[d],
                    work.constrained_volume_m3[d],
                    work.flux_volume_m3[d],
                    work.free_force_n[d],
                    work.free_power_w[d],
                    work.divergence_power_w[d],
                    work.boundary_power_w[d],
                    work.defect_power_w[d],
                    work.abs_defect_power_w[d],
                    check.exterior[d],
                    load.cell_n[d],
                    load.linear_n[d],
                    applied,
                    -SOLID * GRADIENT[d],
                    check.kinetic[d],
                    check.correction[d],
                ];
                write!(
                    out,
                    "{backend},{n},{shift_cells},{case},{metric},{axis},{}",
                    report.pressure.iterations
                )?;
                for v in values {
                    if !v.is_finite() {
                        return Err("unrepresentable pressure comparison".into());
                    }
                    write!(out, ",{v:.17e}")?;
                }
                writeln!(out)?;
            }
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let backend = args.next().ok_or("expected cpu-mg or cuda-mg")?;
    let n = args.next().ok_or("expected voxels per metre")?.parse()?;
    let mut options = args.peekable();
    let shift = match options.peek().map(String::as_str) {
        Some("--gravity-split") | None => 0.,
        Some(s) => {
            let value = s.parse()?;
            options.next();
            value
        }
    };
    let split = match options.next().as_deref() {
        None => false,
        Some("--gravity-split") if options.next().is_none() => true,
        _ => return Err("expected an optional shift followed by --gravity-split".into()),
    };
    study(&backend, n, shift, split, std::io::stdout().lock())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translated_bracket_distinguishes_balance_from_pressure_work() {
        let mut output = Vec::new();
        study("cpu-mg", 16, 0.25, false, &mut output).unwrap();
        let data = String::from_utf8(output).unwrap();
        let mut lines = data.lines();
        assert_eq!(lines.next(), Some(HEADER));
        let mut mismatch = 0.;
        for (case, metric) in [
            ("hydro", "standard"),
            ("hydro", "adjoint"),
            ("flow", "standard"),
            ("flow", "adjoint"),
            ("matched", "adjoint"),
        ] {
            for axis in ["x", "y", "z"] {
                let row: Vec<_> = lines.next().unwrap().split(',').collect();
                assert_eq!(row.len(), HEADER.split(',').count());
                assert_eq!(&row[..6], &["cpu-mg", "16", "0.25", case, metric, axis]);
                let value = |key| {
                    let i = HEADER.split(',').position(|col| col == key).unwrap();
                    row[i].parse::<f64>().unwrap()
                };
                if metric == "standard" || case == "matched" {
                    assert!(value("pressure_rms_pa") < 1e-9);
                    assert!(value("speed_max_m_s") < 1e-9);
                } else {
                    assert!(value("speed_rms_m_s") > 1e-6);
                }
                if metric == "adjoint" {
                    assert_eq!(value("abs_defect_power_w"), 0.);
                } else if case == "flow" {
                    mismatch += value("abs_defect_power_w");
                }
                let energy = value("kinetic_change_j") + value("correction_j");
                assert!((energy - DT * value("free_power_w")).abs() < 1e-14);
            }
        }
        assert!(mismatch > 1e-8);
        assert_eq!(lines.next(), None);
    }

    #[test]
    fn gravity_split_recovers_head_without_hiding_dynamic_or_work_errors() {
        let mut out = Vec::new();
        study("cpu-mg", 16, 0.25, true, &mut out).unwrap();
        let csv = String::from_utf8(out).unwrap();
        let mut lines = csv.lines();
        let columns: Vec<_> = lines.next().unwrap().split(',').collect();
        let mut defect = 0.;
        for case in ["hydro", "flow", "dynamic", "loaded", "matched"] {
            for axis in ["x", "y", "z"] {
                let row: Vec<_> = lines.next().unwrap().split(',').collect();
                assert_eq!(&row[..5], &["cpu-mg", "16", "0.25", case, axis]);
                assert_eq!(row.len(), columns.len());
                let value = |key| {
                    let i = columns.iter().position(|&col| col == key).unwrap();
                    row[i].parse::<f64>().unwrap()
                };
                if matches!(case, "loaded" | "dynamic") {
                    assert!(value("speed_rms_m_s") > 1e-6);
                } else {
                    assert!(value("speed_max_m_s") < 1e-9);
                    assert!(value("pressure_rms_pa") < 1e-9);
                }
                if case == "loaded" {
                    assert!(value("head_shift_speed_max_m_s") < 1e-9);
                    assert!(value("head_shift_pressure_max_pa") < 1e-9);
                }
                let excess = value("potential_flux_power_w") - value("gravity_power_w");
                assert!((excess - value("defect_power_w")).abs() < 1e-14);
                let energy = value("kinetic_change_j") + value("correction_j");
                assert!((energy - DT * value("free_power_w")).abs() < 1e-14);
                if case == "flow" {
                    defect += value("abs_defect_power_w");
                }
            }
        }
        assert!(defect > 1e-8);
        assert_eq!(lines.next(), None);
    }

    #[test]
    fn invalid_studies_write_no_header() {
        let mut out = Vec::new();
        for (backend, n, offset) in [
            ("cuda", 32, 0.),
            ("cpu-mg", 15, 0.),
            ("cpu-mg", 257, 0.),
            ("cpu-mg", 32, f64::NAN),
            ("cpu-mg", 32, 1.1),
        ] {
            assert!(study(backend, n, offset, false, &mut out).is_err());
        }
        assert!(out.is_empty());
    }
}
