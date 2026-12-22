//! Work of the actual quadratic update, one row per accepted interval.
use super::{Flow, LayeredReport, Result, Write};

pub(super) const HEADER: &str = "step,time,dt,law,cells,limited_cells,min_scale,frozen_loss_j,absolute_work_j,initial_j,final_j,change_j,advection_j,predictor_inlet_j,predictor_divergence_j,predictor_increment_j,stress_inlet_j,correction_loss_j,stress_explicit_j,stress_implicit_loss_j,projection_inlet_j,projection_divergence_j,projection_loss_j,advection_residual_j,predictor_residual_j,stress_residual_j,projection_residual_j,residual_j,bulk_loss_j,molecular_bulk_loss_j,wall_loss_j,end_work_j,strain_production,k_production,omega_production,limited_yz,limited_xz,limited_xy";

pub(super) fn write(
    out: &mut impl Write,
    flow: &Flow,
    step: u64,
    dt: f64,
    report: &LayeredReport,
) -> Result<()> {
    let q = flow.quadratic_report().ok_or("missing quadratic report")?;
    let e = q.energy;
    let s = report.stress;
    let t = report.turbulence;
    write!(
        out,
        "{step},{},{dt},qcr2000,{},{}",
        report.time_s, q.cells, q.limited_cells
    )?;
    for value in [
        q.min_scale,
        q.frozen_loss_j,
        q.absolute_work_j,
        e.initial_j,
        e.final_j,
        e.change_j,
        e.advection_j,
        e.predictor_inlet_j,
        e.predictor_divergence_j,
        e.predictor_increment_j,
        e.stress_inlet_j,
        e.correction_loss_j,
        e.stress_explicit_j,
        e.stress_implicit_loss_j,
        e.projection_inlet_j,
        e.projection_divergence_j,
        e.projection_loss_j,
        e.advection_residual_j,
        e.predictor_residual_j,
        e.stress_residual_j,
        e.projection_residual_j,
        e.residual_j,
        s.bulk_loss_j,
        s.molecular_bulk_loss_j,
        s.wall_loss_j,
        s.end_work_j,
        t.strain_production,
        t.k.production,
        t.omega.production,
    ] {
        if !value.is_finite() {
            return Err("nonfinite quadratic work".into());
        }
        write!(out, ",{value}")?;
    }
    let [yz, xz, xy] = q.limited_edges;
    writeln!(out, ",{yz},{xz},{xy}")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Mode, Options, Tables, tests::case};

    #[test]
    fn coupled_flag_is_independent_of_observation_options() -> Result<()> {
        let options = |s: &str| Options::parse(s.split_whitespace().map(String::from));
        assert!(!options("--growth --stresses")?.coupled);
        assert!(options("--qcr2000")?.coupled);
        assert!(options("--growth --stresses --qcr2000 --clock replay")?.coupled);
        assert!(options("--qcr2000 --qcr2000").is_err());
        assert!(options("--clock --qcr2000").is_err());
        Ok(())
    }

    #[test]
    fn energy_history_covers_every_accepted_step_in_order() -> Result<()> {
        let mut c = case(Mode::Limited, 0.02)?;
        c.options.coupled = true;
        let mut flow = c.flow()?;
        assert!(flow.quadratic_stress_enabled());
        let mut tables = Tables::<Vec<u8>>::default();
        assert!(c.march(&mut flow, &mut tables, None).is_err());
        assert!(flow.report().is_none());
        tables.coupled = Some(Vec::new());
        c.march(&mut flow, &mut tables, None)?;
        let work = String::from_utf8(tables.coupled.unwrap())?;
        let mut rows = work.lines();
        assert_eq!(rows.next(), Some(HEADER));
        let solved = String::from_utf8(tables.budgets)?;
        for budget in solved.lines().skip(1) {
            let row = rows.next().unwrap();
            let parts: Vec<_> = row.split(',').collect();
            assert_eq!(parts.len(), HEADER.split(',').count());
            assert!(parts[..3].iter().copied().eq(budget.split(',').take(3)));
            assert_eq!(parts[3], "qcr2000");
            assert!(
                parts[4..]
                    .iter()
                    .all(|v| v.parse::<f64>().unwrap().is_finite())
            );
        }
        assert_eq!(rows.next(), None);
        let last = flow.quadratic_report().unwrap();
        let last_row = work.lines().next_back().unwrap();
        let values = |key| {
            let pos = HEADER.split(',').position(|s| s == key).unwrap();
            last_row
                .split(',')
                .nth(pos)
                .unwrap()
                .parse::<f64>()
                .unwrap()
        };
        assert_eq!(values("correction_loss_j"), last.energy.correction_loss_j);
        assert_eq!(values("frozen_loss_j"), last.frozen_loss_j);
        assert_eq!(values("residual_j"), last.energy.residual_j);
        assert_eq!(
            values("omega_production"),
            flow.report().unwrap().turbulence.omega.production
        );
        Ok(())
    }
}
