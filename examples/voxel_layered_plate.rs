//! Laminar plate on a wall-normal mesh, with the leading edge 0.25 m
//! upstream. Compare the final field against Blasius in 0.5 ≤ x ≤ 0.75 m.
//! The impermeable slip lid can introduce a streamwise pressure gradient.
#[path = "voxel_plate_entrance/blasius.rs"]
mod blasius;
#[path = "voxel_plate_common/mod.rs"]
mod common;
#[path = "voxel_layered_plate/open.rs"]
mod open;
use open::{Mode, Monitor};

use blasius::Blasius;
use rheon::{
    Axis,
    voxel_material::{
        MAX_VOXEL_AXIS_CELLS, MaterialProperties, SstInflow,
        layered::{Duct, LayeredSstSimulation, Profile, TopOpening},
    },
};
use std::io::{self, Write};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const USAGE: &str = "voxel_layered_plate NX NY HEIGHT GROWTH END_S DT [lid|developed|pressure|similarity|pair|pair-similarity]
Use pair modes with GROWTH=0 to compare the uniform solver at the same timesteps.
GROWTH from 0 (uniform) through 8. SI units, U∞ = 1 m/s and density = 1 kg/m³.";
const X0: f64 = 0.25;
const NU: f64 = 1. / 25000.;
const NZ: usize = 4;
const DIV_LIMIT: f64 = 1e-7;

struct Case {
    nx: usize,
    ny: usize,
    height: f64,
    growth: f64,
    end: f64,
    dt: f64,
    mode: Mode,
}

impl Case {
    fn parse() -> Result<Self> {
        let mut args = std::env::args().skip(1);
        let mut next = || args.next().ok_or(USAGE);
        let case = Self {
            nx: next()?.parse()?,
            ny: next()?.parse()?,
            height: next()?.parse()?,
            growth: next()?.parse()?,
            end: next()?.parse()?,
            dt: next()?.parse()?,
            mode: Mode::parse(args.next().as_deref())?,
        };
        if args.next().is_some()
            || ![case.nx, case.ny]
                .into_iter()
                .all(|n| (4..=MAX_VOXEL_AXIS_CELLS).contains(&n))
            || !(0.0..=8.0).contains(&case.growth)
            || case.mode.paired() && case.growth != 0.
            || [case.height, case.end, case.dt]
                .into_iter()
                .any(|x| x <= 0. || !x.is_normal())
            || case.end / case.dt > u32::MAX as f64
        {
            return Err(USAGE.into());
        }
        Ok(case)
    }

    fn dx(&self) -> f64 {
        (1. - X0) / self.nx as f64
    }

    fn flow(&self, reference: &Blasius) -> Result<LayeredSstSimulation> {
        let n = self.ny;
        let dy = self.height / n as f64;
        let y: Vec<_> = (0..=n)
            .map(|j| {
                if self.growth == 0. {
                    j as f64 * dy
                } else {
                    let s = j as f64 / n as f64;
                    self.height * ((self.growth * s).exp_m1() / self.growth.exp_m1())
                }
            })
            .collect();
        if y[1] > 5. * (NU * 0.5).sqrt() {
            return Err("first layer too thick to compare full slabs at eta <= 5".into());
        }
        let mut u = vec![0.; n * NZ];
        let mut v = vec![0.; (n + 1) * NZ];
        for k in 0..NZ {
            for j in 0..n {
                u[j + n * k] = if self.growth == 0. {
                    reference.face(Axis::X, [0, j, k], X0, self.dx(), dy)
                } else {
                    slab(reference, X0, y[j], y[j + 1])
                };
                if j > 0 {
                    v[j + (n + 1) * k] = reference.velocity(X0, y[j])[1];
                }
            }
        }
        if self.mode.open() {
            for k in 0..NZ {
                v[n + (n + 1) * k] = reference.velocity(X0, y[n])[1];
            }
        }
        let backflow = SstInflow { k: 0., omega: 100. };
        let duct = Duct {
            nx: self.nx,
            nz: NZ,
            dx: self.dx(),
            dz: 0.01,
            y: &y,
            fluid: MaterialProperties::new(1., NU)?,
            free_lid: true,
            developed: self.mode == Mode::Developed,
            backflow,
        };
        let initial = Profile {
            u: &u,
            v: &v,
            w: &vec![0.; n * NZ],
            scalars: &vec![backflow; n * NZ],
            pressure_drop_per_m: 0.,
        };
        if !self.mode.open() {
            return Ok(LayeredSstSimulation::new(duct, initial, 512 << 20)?);
        }
        let top = TopOpening {
            backflow,
            tangential: None,
        };
        let mut flow = LayeredSstSimulation::new_with_pressure_top(duct, initial, top, 512 << 20)?;
        if self.mode.similarity() {
            flow.initialize_velocity(DIV_LIMIT, |a, p| self.sample(reference, &y, a, p))?;
        }
        Ok(flow)
    }

    fn run(&self, out: &mut impl Write) -> Result<()> {
        let solution = Blasius::new(NU, 1.);
        let mut flow = self.flow(&solution)?;
        let mut monitor = Monitor::new(self, &flow, &solution)?;
        let mut steps = 0_u64;
        let (mut t, mut div, mut cfl) = (0., 0_f64, 0_f64);
        let (mut donor, mut bulk, mut wall) = (0., 0., 0.);
        while t < self.end {
            steps += 1;
            // Place each nominal time independently to avoid a tiny last
            // projection interval after many rounded additions of dt.
            let next = steps as f64 * self.dt;
            let target = if self.end - next <= 4. * f64::EPSILON * self.end {
                self.end
            } else {
                next
            };
            let dt = common::output_step(self.end - t, target - t);
            let r = flow.advance(dt, DIV_LIMIT, || false)?;
            monitor.observe(self, &flow, r, dt)?;
            if r.turbulence.k.after != 0. || r.turbulence.strain_production != 0. {
                return Err("laminar control produced turbulent kinetic energy".into());
            }
            div = div.max(r.max_divergence_per_s);
            cfl = cfl.max(r.advection.courant);
            donor += r.advection.donor_dissipation_j;
            bulk += r.stress.bulk_loss_j;
            wall += r.stress.wall_loss_j;
            t = r.time_s;
        }
        if t != self.end || ![donor, bulk, wall].into_iter().all(f64::is_finite) {
            return Err("incomplete run or nonfinite energy diagnostic".into());
        }
        let y = flow.y_faces();
        let p = self.compare(y, flow.velocity(Axis::X), flow.pressure(), &solution)?;
        let (extra_names, extra_values) = monitor.finish(self, &flow, &solution)?;
        let force = flow
            .report()
            .ok_or("missing final step")?
            .stress
            .wall_force_n[0][0];
        writeln!(
            out,
            "nx,ny,height,growth,end_s,dt,developed,steps,h0_m,stations,slabs,cf_relative_pct,cf_bias_pct,cf_sampling_pct,u_relative_pct,u_overshoot_m_s,wall_dpdx_pa_m,div_max,courant_max,last_plate_force_n,donor_dissipation_j,bulk_loss_j,wall_loss_j{extra_names}"
        )?;
        writeln!(
            out,
            "{},{},{},{},{t},{},{},{steps},{},{},{},{},{},{},{},{},{},{div},{cfl},{force},{donor},{bulk},{wall}{extra_values}",
            self.nx,
            self.ny,
            self.height,
            self.growth,
            self.dt,
            self.mode == Mode::Developed,
            flow.y_faces()[1],
            p.stations,
            p.slabs,
            p.cf.percent()?,
            p.bias_pct,
            p.sampling.percent()?,
            p.u.percent()?,
            p.overshoot,
            p.dpdx
        )?;
        Ok(())
    }

    fn compare(&self, y: &[f64], u: &[f64], p: &[f64], solution: &Blasius) -> Result<Comparison> {
        let dx = self.dx();
        let mut result = Comparison {
            overshoot: f64::NEG_INFINITY,
            ..Default::default()
        };
        let mut target_sum = 0.;
        for i in 0..self.nx {
            let x = X0 + (i as f64 + 0.5) * dx;
            if !(0.5..=0.75).contains(&x) {
                continue;
            }
            result.stations += 1;
            let expected_cf = 2. * 0.332_057_336_215 * (NU / x).sqrt();
            let cf = |speed| 4. * NU * speed / y[1];
            result
                .sampling
                .add(cf(slab(solution, x, 0., y[1])), expected_cf, 1.);
            target_sum += expected_cf;
            for k in 0..NZ {
                let c = i + self.nx * self.ny * k;
                result.dpdx += (p[c + 1] - p[c - 1]) / (2. * dx * NZ as f64);
            }
            for (j, pair) in y.windows(2).enumerate() {
                let mut speed = 0.;
                for k in 0..NZ {
                    let f = i + (self.nx + 1) * (j + self.ny * k);
                    speed += 0.5 * (u[f] + u[f + 1]) / NZ as f64;
                }
                result.overshoot = result.overshoot.max(speed - 1.);
                if j == 0 {
                    result.cf.add(cf(speed), expected_cf, 1.);
                    result.bias_pct += cf(speed) - expected_cf;
                }
                // Keep complete slabs through eta=5. Their physical widths
                // supply the quadrature weights on a graded mesh.
                if pair[1] <= 5. * (NU * x).sqrt() {
                    result.slabs += 1;
                    result.u.add(
                        speed,
                        slab(solution, x, pair[0], pair[1]),
                        pair[1] - pair[0],
                    );
                }
            }
        }
        result.bias_pct *= 100. / target_sum;
        result.dpdx /= result.stations as f64;
        if ![result.dpdx, result.bias_pct, result.overshoot]
            .into_iter()
            .all(f64::is_finite)
        {
            return Err("invalid plate comparison window".into());
        }
        Ok(result)
    }
}

fn slab(flow: &Blasius, x: f64, lo: f64, hi: f64) -> f64 {
    (flow.psi(x, hi) - flow.psi(x, lo)) / (hi - lo)
}

#[derive(Default)]
struct Norm {
    error: f64,
    reference: f64,
}

impl Norm {
    fn add(&mut self, actual: f64, target: f64, weight: f64) {
        self.error += weight * (actual - target).powi(2);
        self.reference += weight * target * target;
    }

    fn percent(&self) -> Result<f64> {
        let r = 100. * (self.error / self.reference).sqrt();
        if !r.is_finite() {
            return Err("empty or nonfinite plate error norm".into());
        }
        Ok(r)
    }
}

#[derive(Default)]
struct Comparison {
    stations: usize,
    slabs: usize,
    cf: Norm,
    sampling: Norm,
    u: Norm,
    bias_pct: f64,
    overshoot: f64,
    dpdx: f64,
}

fn main() -> Result<()> {
    let mut out = io::stdout().lock();
    Case::parse()?.run(&mut out)?;
    Ok(out.flush()?)
}

#[test]
fn uniform_and_graded_laminar_runs_reach_the_requested_time() {
    for (growth, developed) in [(0., false), (2., true)] {
        let case = Case {
            nx: 12,
            ny: 16,
            height: 0.08,
            growth,
            end: 0.0025,
            dt: 0.001,
            mode: if developed {
                Mode::Developed
            } else {
                Mode::Lid
            },
        };
        let mut csv = Vec::new();
        case.run(&mut csv).unwrap();
        let text = String::from_utf8(csv).unwrap();
        let mut lines = text.lines();
        let names: Vec<_> = lines.next().unwrap().split(',').collect();
        let values: Vec<_> = lines.next().unwrap().split(',').collect();
        assert_eq!(names.len(), values.len());
        assert!(lines.next().is_none());
        let value = |name: &str| {
            values[names.iter().position(|&x| x == name).unwrap()]
                .parse::<f64>()
                .unwrap()
        };
        assert_eq!(value("end_s"), case.end);
        assert_eq!(value("steps"), 3.);
        assert_eq!(value("stations"), 4.);
        assert!(value("slabs") > 4.);
        assert!(value("div_max") <= DIV_LIMIT);
        assert!(value("cf_relative_pct").is_finite());
        assert!(value("u_relative_pct").is_finite());
        assert!(value("last_plate_force_n") > 0.);
    }
}
