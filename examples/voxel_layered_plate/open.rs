//! Match an independent uniform-grid calculation at every accepted time.
use super::{
    Axis, Blasius, Case, DIV_LIMIT, LayeredSstSimulation, NU, NZ, Result, SstInflow, USAGE, X0,
    common, slab,
};
use rheon::voxel_material::{MomentumTransport, OpenSstSimulation, layered::LayeredReport};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Lid,
    LidAudit,
    Developed,
    Pressure,
    Similarity,
    Pair,
    PairSimilarity,
}

impl Mode {
    pub(super) fn parse(name: Option<&str>) -> Result<Self> {
        match name {
            None => Ok(Self::Lid),
            Some("lid") => Ok(Self::LidAudit),
            Some("developed") => Ok(Self::Developed),
            Some("pressure") => Ok(Self::Pressure),
            Some("similarity") => Ok(Self::Similarity),
            Some("pair") => Ok(Self::Pair),
            Some("pair-similarity") => Ok(Self::PairSimilarity),
            _ => Err(USAGE.into()),
        }
    }
    pub(super) fn open(self) -> bool {
        !matches!(self, Self::Lid | Self::LidAudit | Self::Developed)
    }
    pub(super) fn similarity(self) -> bool {
        matches!(self, Self::Similarity | Self::PairSimilarity)
    }
    pub(super) fn paired(self) -> bool {
        matches!(self, Self::Pair | Self::PairSimilarity)
    }
}

impl Case {
    pub(super) fn sample(&self, s: &Blasius, y: &[f64], axis: Axis, p: [usize; 3]) -> f64 {
        let [i, j, _] = p;
        if !self.mode.similarity() && axis != Axis::X {
            return 0.;
        }
        let i = if self.mode.similarity() { i } else { 0 };
        let dx = self.dx();
        if self.growth == 0. {
            return s.face(axis, [i, j, p[2]], X0, dx, self.height / self.ny as f64);
        }
        let x = X0 + i as f64 * dx;
        match axis {
            Axis::X => slab(s, x, y[j], y[j + 1]),
            Axis::Y => (s.psi(x, y[j]) - s.psi(X0 + (i + 1) as f64 * dx, y[j])) / dx,
            Axis::Z => 0.,
        }
    }

    fn control(&self, flow: &LayeredSstSimulation, s: &Blasius) -> Result<OpenSstSimulation> {
        if self.growth != 0. {
            return Err("uniform control requires zero grading".into());
        }
        let mut control = common::Domain {
            nx: self.nx,
            ny: self.ny,
            height: self.height,
            x0: X0,
            re: 1. / NU,
            reservoir: SstInflow { k: 0., omega: 100. },
            lid: false,
            momentum: MomentumTransport::DonorCell,
            matched: true,
        }
        .flow(1., None)?;
        let y = flow.y_faces();
        control.initialize_profiled_inlet(
            Axis::X,
            false,
            |a, p| self.sample(s, y, a, p),
            |a, p| {
                if a == Axis::Y {
                    s.velocity(X0, y[p[1]])[1]
                } else {
                    0.
                }
            },
        )?;
        for a in [Axis::X, Axis::Y, Axis::Z] {
            if control.state().velocity(a) != flow.velocity(a) {
                return Err("initial MAC velocities differ".into());
            }
        }
        let (k, omega) = control.fields();
        if [k, omega] != flow.turbulence() {
            return Err("initial SST scalars differ".into());
        }
        Ok(control)
    }
}

#[derive(Default)]
pub(super) struct Monitor {
    control: Option<OpenSstSimulation>,
    control_div: f64,
    top_in: f64,
    top_out: f64,
    kinetic: f64,
    impulse: f64,
    work: f64,
    exit_min: f64,
    volume_error: f64,
}

impl Monitor {
    pub(super) fn new(case: &Case, flow: &LayeredSstSimulation, s: &Blasius) -> Result<Self> {
        Ok(Self {
            control: case
                .mode
                .paired()
                .then(|| case.control(flow, s))
                .transpose()?,
            exit_min: f64::INFINITY,
            ..Default::default()
        })
    }

    pub(super) fn observe(
        &mut self,
        case: &Case,
        flow: &LayeredSstSimulation,
        r: LayeredReport,
        dt: f64,
    ) -> Result<()> {
        if let Some(s) = self.control.as_mut() {
            let step = s.step(dt, |_| false)?;
            if step.dt != dt || s.state().time() != r.time_s {
                return Err(
                    "uniform solver shortened a step, reduce DT for both calculations".into(),
                );
            }
            let div = step.projection.actual_divergence_max;
            self.control_div = self.control_div.max(div);
            let q = s.report().ok_or("missing uniform SST report")?;
            if div > DIV_LIMIT || q.k.after != 0. || q.strain_production != 0. {
                return Err("uniform control failed".into());
            }
        }
        if let Some(top) = r.top {
            self.top_in += top.inflow_m3;
            self.top_out += top.outflow_m3;
            self.kinetic += r.advection.top_kinetic_transport_j;
            self.impulse += r.advection.top_impulse[0];
            self.work += top.pressure_work_j;
        }
        let mut rate = 0.;
        let nx = case.nx;
        let ny = case.ny;
        let u = flow.velocity(Axis::X);
        let v = flow.velocity(Axis::Y);
        for k in 0..NZ {
            for (j, y) in flow.y_faces().windows(2).enumerate() {
                let left = (j + k * ny) * (nx + 1);
                let exit = u[left + nx];
                self.exit_min = self.exit_min.min(exit);
                rate += (exit - u[left]) * (y[1] - y[0]) * 0.01;
            }
            let start = nx * (ny + k * (ny + 1));
            rate += v[start..start + nx].iter().sum::<f64>() * case.dx() * 0.01;
        }
        self.volume_error = self.volume_error.max(rate.abs());
        Ok(())
    }

    pub(super) fn finish(
        &self,
        case: &Case,
        flow: &LayeredSstSimulation,
        s: &Blasius,
    ) -> Result<(String, String)> {
        let mut names = String::new();
        let mut values = String::new();
        if case.mode.open() || case.mode == Mode::LidAudit {
            names.push_str(",similarity_start,top_in_m3,top_out_m3,top_kinetic_j,top_x_ns,top_pressure_gradient_work_j,exit_min_m_s,volume_error_m3_s");
            values = format!(
                ",{},{},{},{},{},{},{},{}",
                case.mode.similarity(),
                self.top_in,
                self.top_out,
                self.kinetic,
                self.impulse,
                self.work,
                self.exit_min,
                self.volume_error
            );
        }
        if let Some(control) = &self.control {
            let state = control.state();
            let p = state.pressure().ok_or("uniform pressure missing")?;
            let stats = case.compare(flow.y_faces(), state.velocity(Axis::X), p, s)?;
            let max = |a: &[f64], b: &[f64]| {
                a.iter()
                    .zip(b)
                    .map(|(x, y)| (x - y).abs())
                    .fold(0., f64::max)
            };
            let [du, dv] = [Axis::X, Axis::Y].map(|a| max(flow.velocity(a), state.velocity(a)));
            let dp = max(flow.pressure(), p);
            names.push_str(
                ",control_cf_pct,control_u_pct,control_div,delta_u_max,delta_v_max,delta_p_max",
            );
            values.push_str(&format!(
                ",{},{},{},{du},{dv},{dp}",
                stats.cf.percent()?,
                stats.u.percent()?,
                self.control_div
            ));
        }
        Ok((names, values))
    }
}

#[test]
fn paired_cases_share_clocks_and_validate_boundary_exchange() -> Result<()> {
    for mode in [Mode::Pair, Mode::PairSimilarity, Mode::Similarity] {
        let mut csv = Vec::new();
        Case {
            nx: 12,
            ny: 16,
            height: 0.08,
            growth: if mode.paired() { 0. } else { 2. },
            end: 0.012,
            dt: 0.001,
            mode,
        }
        .run(&mut csv)?;
        let text = String::from_utf8(csv)?;
        let mut lines = text.lines();
        let names: Vec<_> = lines.next().unwrap().split(',').collect();
        let values: Vec<_> = lines.next().unwrap().split(',').collect();
        assert_eq!(names.len(), values.len());
        let get = |key: &str| {
            values[names.iter().position(|&n| n == key).unwrap()]
                .parse::<f64>()
                .unwrap()
        };
        assert!(get("volume_error_m3_s") < 1e-14);
        assert!(get("top_out_m3") > 0.);
        if mode.paired() {
            assert!(get("delta_u_max") < 0.01);
        }
    }
    Ok(())
}
