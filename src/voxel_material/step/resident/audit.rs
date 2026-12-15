//! Admission checks use the actual applied stresses and the RK transfers,
//! independent of the moments sampled for comparison against DNS.
use super::{
    ChannelForcing, ChannelPlane, ChannelRows, Error, GridGeometry, ResidentChannel, ResidentStep,
    State, sum,
};

const DIVERGENCE_LIMIT: f64 = 1e-7;

fn check(stage: &'static str, actual: f64, budget: f64) -> Result<(), Error> {
    if !actual.is_finite() || !budget.is_finite() {
        return Err(Error::ArithmeticFailure);
    }
    if actual > budget {
        return Err(Error::Balance {
            stage,
            actual,
            budget,
        });
    }
    Ok(())
}
fn maximum(rows: &[ChannelRows], i: usize) -> f64 {
    rows.iter().map(|r| r[i]).fold(0., f64::max)
}
impl State {
    pub(super) fn measure(&mut self, g: &GridGeometry, rows: &[ChannelRows]) -> Result<(), Error> {
        if rows.iter().flatten().any(|v| !v.is_finite()) {
            return Err(Error::ArithmeticFailure);
        }
        let v = g.cell_volume() * g.cell_len() as f64;
        let n = rows.len() as f64;
        self.bulk = sum(rows.iter().map(|r| r[0]))? / n;
        self.kinetic = sum(rows.iter().map(|r| r[7]))? / n * v;
        self.rate = maximum(rows, 8);
        self.divergence = maximum(rows, 9);
        if !v.is_normal() || !self.kinetic.is_finite() {
            return Err(Error::ArithmeticFailure);
        }
        if self.divergence > DIVERGENCE_LIMIT {
            return Err(Error::Divergence {
                actual: self.divergence,
                limit: DIVERGENCE_LIMIT,
            });
        }
        for (p, r) in self.planes.iter_mut().zip(rows) {
            *p = ChannelPlane {
                moments: [r[0], r[1], r[2], r[3], r[4], r[5], r[6]],
                molecular_pa: r[17],
                modeled_pa: r[18],
                advective_pa: r[19],
                pressure_delta: r[24],
            };
        }
        Ok(())
    }
}

pub(super) struct Interval {
    pub dt: f64,
    pub attempt: usize,
    pub change: f64,
    pub midpoint: f64,
    pub drive: ChannelForcing,
    pub courant: f64,
}

impl ResidentChannel {
    pub(super) fn audit(&self, input: Interval) -> Result<ResidentStep, Error> {
        let Interval {
            dt,
            attempt,
            change,
            midpoint,
            drive,
            courant,
        } = input;
        let rows = &self.scratch;
        let ny = rows.len();
        let g = &self.grid;
        let v = g.cell_volume() * g.cell_len() as f64;
        let h = g.spacing()[1];
        let current = &self.state;
        let next = &self.trial;
        let total = |i: usize| sum(rows.iter().map(|r| r[i]));
        let integral = |i: usize| total(i).map(|s| s / (ny as f64) * v);
        let wall_pa = [rows[0][17], rows[ny - 1][20]];
        let rhs_l2 = total(21)?.sqrt();
        let pressure_residual_l2 = total(22)?.sqrt();
        check(
            "channel RHS compatibility",
            total(26)?.abs(),
            64. * f64::EPSILON * total(27)?,
        )?;
        check(
            "channel pressure residual",
            pressure_residual_l2,
            1e-12_f64.max(1e-9 * rhs_l2),
        )?;
        check(
            "channel predicted divergence",
            maximum(rows, 23) * dt / g.cell_volume(),
            DIVERGENCE_LIMIT,
        )?;
        let scale = 1. + current.bulk.abs() + next.bulk.abs() + change.abs();
        if let ChannelForcing::BulkSpeed(target) = drive {
            check(
                "channel controlled speed",
                (next.bulk - target).abs(),
                2e-12 * scale,
            )?;
        }
        let mut max_layer_defect = 0_f64;
        for (j, (&old, &new)) in current.planes.iter().zip(&next.planes).enumerate() {
            let high = next.planes.get(j + 1).map_or(-wall_pa[1], |p| p.total_pa());
            let net = dt * (high - new.total_pa()) / h;
            let actual = new.moments[0] - old.moments[0];
            let defect = (actual - change - net - new.pressure_delta).abs();
            let allowed = 2e-11 * (scale + old.moments[0].abs() + new.moments[0].abs() + net.abs());
            check("channel layer pressure", new.pressure_delta.abs(), allowed)?;
            check("channel layer momentum", defect, allowed)?;
            max_layer_defect = max_layer_defect.max(defect);
        }
        let impulse_defect_ns = v
            * (next.bulk - current.bulk - change
                + dt * (wall_pa[0] + wall_pa[1]) / (ny as f64 * h))
                .abs();
        check(
            "channel impulse",
            impulse_defect_ns,
            1e-9 * v * (1. + current.bulk.abs()),
        )?;
        let dissipation_j = dt * integral(12)?;
        let explicit_j = integral(13)?;
        let work_defect_j = (dissipation_j - dt * integral(14)?).abs();
        check(
            "channel stress work",
            work_defect_j,
            2e-11 * (dt * integral(25)? + dissipation_j),
        )?;
        let advected = integral(10)?;
        let diffused = integral(11)?;
        check(
            "channel viscous energy",
            (diffused - advected + dissipation_j - explicit_j).abs(),
            2e-11 * (advected + diffused + dissipation_j + explicit_j),
        )?;
        let drive_impulse_ns = change * v;
        let drive_work_j = midpoint * drive_impulse_ns;
        let projection_loss_j = diffused + drive_work_j - next.kinetic;
        check(
            "channel projection energy",
            -projection_loss_j,
            2e-10 * (diffused + drive_work_j.abs() + next.kinetic),
        )?;
        Ok(ResidentStep {
            dt,
            attempts: attempt,
            wall_pa,
            bulk: next.bulk,
            kinetic_j: next.kinetic,
            dissipation_j,
            explicit_j,
            advection_loss_j: current.kinetic - advected,
            projection_loss_j,
            drive_impulse_ns,
            drive_work_j,
            nu_t_mean: total(15)? / (ny as f64),
            nu_t_peak: maximum(rows, 16),
            max_divergence: next.divergence,
            pressure_residual_l2,
            rhs_l2,
            courant,
            max_layer_defect,
            impulse_defect_ns,
            work_defect_j,
        })
    }
}
