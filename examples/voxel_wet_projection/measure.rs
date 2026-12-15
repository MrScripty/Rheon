//! Compare pressure samples, physical flux and the independent momentum
//! reaction. Both component RMS speeds use open face area as the weight.
use super::{
    Case, DT, Fields, Metric, RHO, Result, State, links,
    solve::{self, Solution},
};

#[derive(Clone, Copy, Default)]
struct Sum(f64, f64);

impl Sum {
    fn add(&mut self, term: f64) {
        let value = term - self.1;
        let sum = self.0 + value;
        self.1 = (sum - self.0) - value;
        self.0 = sum;
    }
}

#[derive(Default)]
struct Norm {
    squared: Sum,
    weight: Sum,
    max: f64,
}

impl Norm {
    fn add(&mut self, v: f64, weight: f64) {
        self.squared.add(v * v * weight);
        self.weight.add(weight);
        self.max = self.max.max(v.abs());
    }
    fn rms(&self) -> f64 {
        (self.squared.0 / self.weight.0).sqrt()
    }
}

fn pressure_error(wet: &[f64], p: &[f64], exact: &[f64]) -> Norm {
    let mut offset = Sum::default();
    let mut volume = Sum::default();
    for (i, &v) in wet.iter().enumerate() {
        offset.add(v * (p[i] - exact[i]));
        volume.add(v);
    }
    let mut error = Norm::default();
    for (i, &v) in wet.iter().enumerate() {
        if v > 0. {
            error.add(p[i] - exact[i] - offset.0 / volume.0, v);
        }
    }
    error
}

pub(super) fn audit(
    state: &State,
    case: &Case,
    metric: &Metric<'_>,
    input: &Fields,
    solution: &Solution,
) -> Result<Vec<(String, f64)>> {
    let cut = metric.cut;
    let p = &solution.pressure;
    let n = cut.geometry().counts()[0];
    let h = 1. / n as f64;
    let error = pressure_error(cut.fluid_volumes(), p, &case.pressure);
    let mut net = vec![0.; p.len()];
    let initial = solve::rhs(cut, &case.target, &mut net)?;
    let mut physical = solution.stored.clone();
    metric.aperture(&mut physical);
    let actual = solve::rhs(cut, &physical, &mut net)?;
    if actual.divergence > super::SETTINGS.divergence_limit || initial.divergence > 1e-8 {
        return Err("physical divergence exceeded tolerance".into());
    }
    // rhs is negative integrated outward flux divided by dt.
    let mut flux = Sum::default();
    for (q, r) in p.iter().zip(net) {
        flux.add(-q * r * DT * DT);
    }
    let mut delta = super::zeros(cut);
    metric.correction(p, &mut delta);
    let mut body = case.gradient.clone();
    metric.aperture(&mut body);
    let mut speed = Norm::default();
    let mut stored = Norm::default();
    let mut forcing = Norm::default();
    let mut kinetic = Sum::default();
    let mut loss = Sum::default();
    let mut work = Sum::default();
    let mut volume = [Sum::default(); 3];
    let mut free = [Sum::default(); 3];
    let mut impulse = [Sum::default(); 3];
    links(cut, |d, f, _, _, area| {
        let v = solution.stored[d][f];
        let m = metric.mass[d][f];
        let u = input[d][f];
        let change = v - u;
        volume[d].add(m / RHO);
        impulse[d].add(m * change);
        free[d].add(-m * delta[d][f] / DT);
        kinetic.add(0.5 * m * (u + v) * change);
        loss.add(0.5 * m * change * change);
        work.add(-m * delta[d][f] * v);
        speed.add(physical[d][f] - case.target[d][f], area);
        stored.add(v - case.target[d][f], area);
        forcing.add((body[d][f] - case.gradient[d][f]) / RHO, area);
    });
    let mut values = vec![];
    let mut emit = |key: &str, v: f64| values.push((key.to_owned(), v));
    emit("pressure_rms_pa", error.rms());
    emit("pressure_max_pa", error.max);
    emit("speed_rms_m_s", speed.rms());
    emit("speed_max_m_s", speed.max);
    emit("stored_rms_m_s", stored.rms());
    emit("stored_max_m_s", stored.max);
    emit("body_rms_m_s2", forcing.rms());
    emit("body_max_m_s2", forcing.max);
    emit("divergence_s_inv", actual.divergence);
    emit("residual_m3_s2", solution.residual.integrated);
    emit("lower_bound", metric.bounds.0);
    emit("upper_bound", metric.bounds.1);
    emit("kinetic_j", kinetic.0);
    emit("loss_j", loss.0);
    emit("work_j", work.0);
    emit("flux_work_j", flux.0);
    emit("target_divergence_s_inv", initial.divergence);

    let reaction = metric
        .weights
        .as_ref()
        .map(|w| w.pressure_force_n(p))
        .transpose()?;
    let surface = state.cut_pressure_balance_for(p)?.total;
    for (d, a) in ["x", "y", "z"].into_iter().enumerate() {
        let stride = n.pow(d as u32);
        let mut end = Sum::default();
        for i in 0..n * n {
            let lo = i % stride + (i / stride) * stride * n;
            let hi = lo + stride * (n - 1);
            end.add(h * h * (p[lo] - p[hi]));
        }
        if reaction.is_some_and(|force| (force[d] - (end.0 - free[d].0)).abs() > 1e-10) {
            return Err("weighted reaction disagrees with pressure impulse".into());
        }
        emit(&format!("volume_{a}_m3"), volume[d].0);
        emit(&format!("impulse_{a}_ns"), impulse[d].0);
        emit(&format!("free_{a}_n"), free[d].0);
        emit(&format!("end_{a}_n"), end.0);
        emit(&format!("force_{a}_n"), end.0 - free[d].0);
        emit(&format!("exact_{a}_n"), case.exact_force[d]);
        emit(&format!("cell_{a}_n"), surface.cell_n[d]);
        emit(&format!("linear_{a}_n"), surface.linear_n[d]);
        emit(&format!("quadratic_{a}_n"), surface.quadratic_n[d]);
    }
    Ok(values)
}
