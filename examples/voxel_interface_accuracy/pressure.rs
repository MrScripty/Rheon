//! Periodic bracket pressure comparison. Keep one uniform and one
//! nested simulation live and borrow their accepted velocity fields.
use super::{
    AXES, Axis, Case, GridGeometry, HEADER, Instant, Interval, RefinedStepReport, Result, Snapshot,
    Study, Sum, Write, bracket, geometry, loads, simulation,
};

const DIAGNOSTICS: &str = "mean_max_m_s,mean_rms_m_s,subface_max_m_s,subface_rms_m_s,target_x_ns,applied_x_ns,residual_x_ns,mean_work_j,subface_applied_j,subface_residual_j,trace_j,returned_j,staggered_j,extra_j,stored_residual_j,paired_residual_j,flux_error_m3_s,divergence_s_inv,mean_delta_rms_m_s,variation_delta_rms_m_s";
const MASS: &str = "mass_stored_j,mass_paired_j,mass_target_j,mass_max_m_s,mass_net_ns";

fn step_size(steps: usize) -> Result<f64> {
    if !matches!(steps, 8 | 16 | 32 | 64) {
        return Err("pressure study requires 8, 16, 32 or 64 equal steps".into());
    }
    Ok(0.016 / steps as f64)
}

// Both X planes lie in full fluid and every parent tile has four
// equal-area child faces. Its mean and deviations are orthogonal.
fn tile_errors(
    full: &GridGeometry,
    reference_x: &[f64],
    grid: &GridGeometry,
    fine_x: &[f64],
    offset_x: usize,
) -> Result<[f64; 2]> {
    let [nx, ny, nz] = grid.counts();
    if [ny, nz] != full.counts()[1..] || !ny.is_multiple_of(2) || !nz.is_multiple_of(2) {
        return Err("expected complete YZ slab planes with 2 × 2 tiles".into());
    }
    let mut means = Sum::default();
    let mut deviations = Sum::default();
    for x in [0, nx] {
        for z in (0..nz).step_by(2) {
            for y in (0..ny).step_by(2) {
                let mut delta = [0.; 4];
                for (k, value) in delta.iter_mut().enumerate() {
                    let mut p = [x, y + k % 2, z + k / 2];
                    let i = grid.face_index(Axis::X, p).ok_or("missing fine X face")?;
                    p[0] += offset_x;
                    let j = full
                        .face_index(Axis::X, p)
                        .ok_or("missing uniform X face")?;
                    *value = fine_x[i] - reference_x[j];
                }
                let mean = delta.iter().sum::<f64>() * 0.25;
                means.add(4. * mean * mean);
                for d in delta {
                    deviations.add((d - mean).powi(2));
                }
            }
        }
    }
    let count = (2 * ny * nz) as f64;
    Ok([means.value, deviations.value].map(|s| (s / count).sqrt()))
}

fn diagnostics(
    r: &RefinedStepReport,
    mode: &str,
    [mean, variation]: [f64; 2],
) -> Result<[f64; 20]> {
    let normal = r
        .normal_pressure
        .ok_or("missing normal pressure accounting")?;
    let sub = r.subface_pressure.ok_or("missing subface pressure")?;
    let stored = r
        .pressure_work_residual_j
        .ok_or("missing pressure work residual")?;
    let (returned, staggered, paired) = match (mode, sub.moment_transfer) {
        ("cycle" | "span" | "matched", Some(m)) => {
            (m.returned_work_j, m.staggered_work_j, m.paired_residual_j)
        }
        ("slope", None) => (0., 0., stored),
        _ => return Err("unexpected pressure transfer for requested method".into()),
    };
    let values = [
        r.pressure_residual_max_m_s
            .ok_or("missing peak pressure residual")?,
        r.pressure_residual_rms_m_s
            .ok_or("missing RMS pressure residual")?,
        sub.maximum_m_s,
        sub.rms_m_s,
        normal.target_ns[0],
        normal.applied_ns[0],
        r.pressure_impulse_residual_ns
            .ok_or("missing pressure impulse residual")?[0],
        normal.residual_work_j,
        sub.applied_work_j,
        sub.residual_work_j,
        sub.trace_work_j,
        returned,
        staggered,
        sub.coarse_deviation_work_j,
        stored,
        paired,
        r.interface_flux_error_m3_s,
        r.coarse
            .projection
            .actual_divergence_max
            .max(r.fine.projection.actual_divergence_max),
        mean,
        variation,
    ];
    if values.iter().any(|v| !v.is_finite()) {
        return Err("nonfinite pressure study diagnostic".into());
    }
    Ok(values)
}

fn mass_diagnostics(r: &RefinedStepReport, matched: bool) -> Result<Option<[f64; 5]>> {
    let mass = match (matched, r.matched_pressure) {
        (false, None) => return Ok(None),
        (true, Some(mass)) => mass,
        _ => return Err("unexpected mass correction for pressure study method".into()),
    };
    if mass.impulse_ns.iter().any(|v| !v.is_finite()) {
        return Err("nonfinite pressure mass impulse".into());
    }
    let values = [
        mass.stored_work_j,
        mass.paired_work_j,
        mass.target_work_j,
        mass.residual_max_m_s,
        mass.impulse_ns.into_iter().map(f64::abs).fold(0., f64::max),
    ];
    if values.iter().any(|v| !v.is_finite()) {
        return Err("nonfinite pressure mass diagnostic".into());
    }
    Ok(Some(values))
}

pub(super) fn run(case: Case<'_>, steps: usize, mode: &str, mut out: impl Write) -> Result<()> {
    let solver = case.solver()?;
    let dt = step_size(steps)?;
    if !matches!(mode, "cycle" | "span" | "matched" | "slope") {
        return Err("expected cycle, span, matched or slope in pressure study".into());
    }
    let study = Study::PeriodicSlab;
    let mesh = bracket()?;
    let full = geometry(&mesh, case.n)?;
    let mut uniform = simulation(&full, solver, case.gx, study)?;
    let parent = simulation(&geometry(&mesh, case.n / 2)?, solver, case.gx, study)?;
    let mut flow = study.refine(parent, case.n / 16, case.passes, mode)?;
    let matched = mode == "matched";
    if matched {
        writeln!(out, "{HEADER},{DIAGNOSTICS},{MASS}")?;
    } else {
        writeln!(out, "{HEADER},{DIAGNOSTICS}")?;
    }
    for step in 1..=steps {
        let start = Instant::now();
        let report = uniform.step(dt, |_| false)?;
        let elapsed_s = start.elapsed().as_secs_f64();
        let frame = Snapshot {
            velocity: AXES.map(|a| uniform.state().velocity(a)),
            loads: loads(&report, step, dt)?,
            elapsed_s,
        };
        let start = Instant::now();
        let refined = flow.step(dt, |_| false)?;
        let nested_s = start.elapsed().as_secs_f64();
        let errors = tile_errors(
            full.geometry(),
            frame.velocity[0],
            flow.fine().geometry(),
            flow.fine().velocity(Axis::X),
            2 * flow.block().lower()[0],
        )?;
        let fields = diagnostics(&refined, mode, errors)?;
        let mass = mass_diagnostics(&refined, matched)?;
        Interval {
            case,
            mode,
            step,
            dt,
            nested_s,
        }
        .write_fields(&full, &frame, &flow, &refined, &mut out)?;
        for value in fields.into_iter().chain(mass.into_iter().flatten()) {
            write!(out, ",{value:.17e}")?;
        }
        writeln!(out)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tile_errors_separate_a_constant_offset_and_alternating_faces() -> Result<()> {
        let full = GridGeometry::new([8, 4, 4], [1.; 3], [0.; 3])?;
        let grid = GridGeometry::new([4; 3], [1.; 3], [2., 0., 0.])?;
        let mut reference = vec![0.; full.face_len(Axis::X)];
        let mut fine = vec![0.; grid.face_len(Axis::X)];
        for y in 0..2 {
            for z in 0..2 {
                // One of eight tiles has a uniform error of +2.
                reference[full.face_index(Axis::X, [2, y, z]).unwrap()] = -2.;
                // One other tile, on the opposite end, has errors of ±4.
                let sign = if z == 0 { -1. } else { 1. };
                reference[full.face_index(Axis::X, [6, y + 2, z + 2]).unwrap()] = -sign;
                fine[grid.face_index(Axis::X, [4, y + 2, z + 2]).unwrap()] = 3. * sign;
            }
        }
        let [mean, variation] = tile_errors(&full, &reference, &grid, &fine, 2)?;
        assert_eq!(mean, 0.5_f64.sqrt());
        assert_eq!(variation, 2_f64.sqrt());
        Ok(())
    }

    #[test]
    fn matched_duration_and_invalid_study_controls() -> Result<()> {
        for steps in [8, 16, 32, 64] {
            assert_eq!(step_size(steps)? * steps as f64, 0.016);
        }
        for suffix in [
            "--pressure-study 8 cycle",
            "1 --pressure-study",
            "1 --pressure-study 8",
            "1 --pressure-study 0 cycle",
            "1 --pressure-study 24 cycle",
            "1 --pressure-study 8 cubic",
            "1 --pressure-study 16 span extra",
            "1 --periodic-slab --pressure-study 32 span",
        ] {
            let args = format!("cpu-mg 32 2 {suffix}")
                .split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>();
            let mut out = Vec::new();
            assert!(super::super::run(&args, &mut out).is_err());
            assert!(out.is_empty());
        }
        Ok(())
    }

    #[test]
    fn slab_pressure_records_close_impulse_and_tile_norms() -> Result<()> {
        let mut uniform = Vec::new();
        for mode in ["cycle", "span", "matched", "slope"] {
            let args =
                ["cpu-mg", "32", "2", "-1", "--pressure-study", "8", mode].map(str::to_owned);
            let mut out = Vec::new();
            super::super::run(&args, &mut out)?;
            let mut rows = std::str::from_utf8(&out)?.lines();
            let expected = if mode == "matched" {
                format!(
                    "{HEADER},{DIAGNOSTICS},mass_stored_j,mass_paired_j,mass_target_j,mass_max_m_s,mass_net_ns"
                )
            } else {
                format!("{HEADER},{DIAGNOSTICS}")
            };
            assert_eq!(rows.next().unwrap(), expected);
            let mut returned = false;
            let mut extra = false;
            for step in 1..=8 {
                let cells: Vec<_> = rows.next().unwrap().split(',').collect();
                assert_eq!(cells.len(), if mode == "matched" { 49 } else { 44 });
                assert_eq!(cells[4], mode);
                assert_eq!(cells[5].parse::<usize>()?, step);
                let row = cells[6..]
                    .iter()
                    .map(|s| s.parse::<f64>())
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                assert!(row.iter().all(|v| v.is_finite()));
                assert!((row[0] - step as f64 * 0.002).abs() < 1e-16);
                assert_eq!(row[1], 0.002);
                if mode == "cycle" {
                    uniform.push(row[2..5].to_vec());
                } else {
                    assert_eq!(&row[2..5], uniform[step - 1].as_slice());
                }
                let [
                    peak,
                    rms,
                    sub_peak,
                    sub_rms,
                    target,
                    applied,
                    missing,
                    _,
                    sub_work,
                    _,
                    _,
                    pressure,
                    staggered,
                    coarse,
                    stored,
                    paired,
                    _,
                    _,
                    mean,
                    variation,
                ] = row[18..38]
                else {
                    panic!("unexpected diagnostic count")
                };
                assert!(peak >= rms && sub_peak >= sub_rms);
                assert!((target - applied - missing).abs() < 1e-14);
                assert!((mean.hypot(variation) - row[14]).abs() < 1e-14);
                let mass_work = if mode == "matched" {
                    let [stored_mass, paired_mass, target_mass, residual, net] = row[38..] else {
                        panic!("unexpected pressure mass diagnostics")
                    };
                    assert!(residual >= 0.);
                    assert!((0.0..1e-14).contains(&net));
                    stored_mass - paired_mass + target_mass
                } else {
                    0.
                };
                assert!(
                    (stored + staggered - pressure - coarse - paired + mass_work).abs() < 1e-15
                );
                if mode == "slope" {
                    assert_eq!((pressure, staggered, paired), (0., 0., stored));
                }
                if matches!(mode, "span" | "matched") {
                    assert_eq!(coarse, 2. * sub_work);
                }
                returned |= pressure != 0.;
                extra |= coarse != 0.;
            }
            assert!(rows.next().is_none());
            assert_eq!(returned, mode != "slope");
            assert_eq!(extra, matches!(mode, "span" | "matched"));
        }
        Ok(())
    }
}
