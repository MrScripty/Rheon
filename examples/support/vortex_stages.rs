//! One-step comparison of split acceleration against exact initial face integrals.
use super::{Axis, Case, Result, State, WallBlock, reference};
use rheon::voxel_material::VoxelMaterialStage as Stage;
use std::io::Write;

const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const HEADER: &str = "backend,n,steps,mode,passes,speed_m_s,dt_s,x_m,dx_m,axis,advection,viscosity,pressure,total,av,ap,vp,peak";

// Only the example retains the stage velocities. Reuse the same storage
// on retries, reading it only if both levels accepted the requested clock.
type Field = [Vec<f64>; 3];

struct Snapshots {
    start: Field,
    transported: Field,
    diffused: Field,
}

impl Snapshots {
    fn new(state: &State) -> Self {
        Self {
            start: AXES.map(|a| state.velocity(a).to_vec()),
            transported: Default::default(),
            diffused: Default::default(),
        }
    }
    fn record(&mut self, stage: Stage, state: &State) {
        let dest = match stage {
            Stage::Transport => &mut self.transported,
            Stage::Viscosity => &mut self.diffused,
            _ => unreachable!("unexpected prediction stage"),
        };
        for (v, a) in dest.iter_mut().zip(AXES) {
            v.clear();
            v.extend_from_slice(state.velocity(a));
        }
    }
    fn planes(
        &self,
        case: Case<'_>,
        speed: f64,
        end: &State,
        covered: Option<WallBlock>,
        out: &mut impl Write,
    ) -> Result<()> {
        let Case {
            backend,
            n,
            steps,
            mode,
            passes,
        } = case;
        let dt = case.dt();
        let grid = end.geometry();
        let h = grid.spacing()[0];
        let [nx, ny, nz] = grid.counts();
        for i in 0..nx {
            if covered.is_some_and(|b| (b.lower()[0]..b.upper()[0]).contains(&i)) {
                continue;
            }
            let x = grid.cell_position([i, 0, 0]).ok_or("plane")?[0];
            for (d, a) in AXES.into_iter().enumerate() {
                let mut sums = [0.; 7];
                let mut peak = 0_f64;
                for k in 0..nz {
                    for j in 0..ny {
                        // Each cell owns half of each adjacent component sample.
                        for side in [0, 1] {
                            let mut p = [i, j, k];
                            p[d] += side;
                            let id = grid.face_index(a, p).ok_or("face")?;
                            let pos = grid.face_position(a, p).ok_or("position")?;
                            let [initial, adv, visc, pres] = reference::rates(a, pos, h, speed);
                            let u = self.start[d][id];
                            if (initial - u).abs() > 1e-13 {
                                return Err("inconsistent analytic seed".into());
                            }
                            let v = self.transported[d][id];
                            let w = self.diffused[d][id];
                            let z = end.velocity(a)[id];
                            let da = (v - u) / dt - adv;
                            let dv = (w - v) / dt - visc;
                            let dp = (z - w) / dt - pres;
                            let total = (z - u) / dt - (adv + visc + pres);
                            for (s, value) in sums.iter_mut().zip([
                                da * da,
                                dv * dv,
                                dp * dp,
                                total * total,
                                da * dv,
                                da * dp,
                                dv * dp,
                            ]) {
                                *s += value;
                            }
                            peak = peak.max(total.abs());
                        }
                    }
                }
                let axis = ["x", "y", "z"][d];
                write!(
                    out,
                    "{backend},{n},{steps},{mode},{passes},{speed:.17e},{dt:.17e},{x:.17e},{h:.17e},{axis}"
                )?;
                for (k, s) in sums.into_iter().enumerate() {
                    let mean = s / (2 * ny * nz) as f64;
                    if !mean.is_finite() {
                        return Err("nonfinite acceleration".into());
                    }
                    let value = if k < 4 { mean.sqrt() } else { mean };
                    write!(out, ",{value:.17e}")?;
                }
                writeln!(out, ",{peak:.17e}")?;
            }
        }
        Ok(())
    }
}

pub(super) fn run(case: Case<'_>, speed: f64, mut out: impl Write) -> Result<()> {
    if !matches!(speed, -0.25 | 0. | 0.25) {
        return Err("expected -0.25, 0 or 0.25 m/s".into());
    }
    let mut sim = case.initial(speed)?;
    let mut outer = Snapshots::new(sim.state());
    if case.uniform() {
        let step = sim.step_with_periodic_stages(
            case.dt(),
            |_| false,
            |stage, state| outer.record(stage, state),
        )?;
        if step.dt != case.dt() {
            return Err("shortened step".into());
        }
        writeln!(out, "{HEADER}")?;
        outer.planes(case, speed, sim.state(), None, &mut out)?;
    } else {
        let mut flow = case.slab(sim, speed)?;
        let mut inner = Snapshots::new(flow.fine());
        let (step, _) = flow.step_with_periodic_stages(
            case.dt(),
            |_| false,
            |stage, c, f| {
                outer.record(stage, c);
                inner.record(stage, f);
            },
        )?;
        if step.fine.dt != case.dt() || step.coarse.dt != case.dt() {
            return Err("shortened step".into());
        }
        writeln!(out, "{HEADER}")?;
        outer.planes(case, speed, flow.coarse(), Some(flow.block()), &mut out)?;
        inner.planes(case, speed, flow.fine(), None, &mut out)?;
    }
    out.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn errors(mode: &str, speed: f64) -> Result<(f64, f64)> {
        let c = Case {
            n: 32,
            backend: "cpu-mg",
            steps: 128,
            mode,
            passes: if mode == "uniform" { 0 } else { 2 },
        };
        let mut bytes = Vec::new();
        run(c, speed, &mut bytes)?;
        let mut lines = std::str::from_utf8(&bytes)?.lines();
        assert_eq!(lines.next(), Some(HEADER));
        let (mut width, mut total, mut lateral) = (0., 0., 0.);
        for line in lines {
            let row: Vec<_> = line.split(',').collect();
            let dx = row[8].parse::<f64>()?;
            let values = row[10..]
                .iter()
                .map(|x| x.parse::<f64>())
                .collect::<std::result::Result<Vec<_>, _>>()?;
            let &[a, v, p, t, av, ap, vp, peak] = values.as_slice() else {
                panic!("missing rate")
            };
            assert!(t <= peak + 1e-14);
            assert!((t * t - (a * a + v * v + p * p + 2. * (av + ap + vp))).abs() < 1e-13);
            if row[9] == "y" {
                lateral += dx * a * a;
            }
            total += dx * t * t;
            width += dx;
        }
        assert_eq!(width, 3.);
        Ok((total.sqrt(), lateral.sqrt()))
    }

    #[test]
    fn tangential_transport_and_total_error_improve_in_both_directions() -> Result<()> {
        for speed in [-0.25, 0., 0.25] {
            let uniform = errors("uniform", speed)?;
            let original = errors("zero-mean", speed)?;
            for method in ["combined", "skew"] {
                let changed = errors(method, speed)?;
                assert!(
                    changed.0 < original.0 && changed.1 < original.1,
                    "{speed} {method} {changed:?} vs {original:?}"
                );
                assert!(uniform.0 < changed.0);
            }
        }
        Ok(())
    }
}
