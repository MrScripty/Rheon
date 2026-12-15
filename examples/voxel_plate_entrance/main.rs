//! Zero-k plate with the leading edge included or upstream of the grid.
//! U∞, density and downstream x are one in SI. Compare with tools/plate_entrance.py.
mod blasius;
#[path = "../voxel_plate_common/mod.rs"]
mod common;
mod momentum;
use blasius::Blasius;
use common::{Domain, NZ, Result, output_step};
use momentum::{Before, Impulse};
use rheon::{
    Axis,
    voxel_material::{MomentumTransport, OpenSstSimulation, SstInflow},
};
use std::io::{BufWriter, Write};

const NU: f64 = 1. / 25000.;
const USAGE: &str = "voxel_plate_entrance NX NY HEIGHT X0 DT_MAX SAMPLES plug|similarity|normal
Grid extends from X0 to 1 metre. One output every 0.5 s.
plug requires X0=0. normal requires X0>0 and omits incoming transverse advection.";

struct Case {
    nx: usize,
    ny: usize,
    height: f64,
    x0: f64,
    dt_max: f64,
    samples: u32,
    start: String,
}

impl Case {
    fn parse() -> Result<Self> {
        let mut args = std::env::args().skip(1);
        let mut next = || args.next().ok_or(USAGE);
        let case = Self {
            nx: next()?.parse()?,
            ny: next()?.parse()?,
            height: next()?.parse()?,
            x0: next()?.parse()?,
            dt_max: next()?.parse()?,
            samples: next()?.parse()?,
            start: next()?,
        };
        if args.next().is_some()
            || !(0.0..0.5).contains(&case.x0)
            || case.samples == 0
            || [case.height, case.dt_max]
                .into_iter()
                .any(|x| !x.is_normal() || x <= 0.)
            || !match case.start.as_str() {
                "plug" => case.x0 == 0.,
                "normal" => case.x0 > 0.,
                "similarity" => true,
                _ => false,
            }
        {
            return Err(USAGE.into());
        }
        Ok(case)
    }

    fn flow(&self) -> Result<OpenSstSimulation> {
        let mut flow = Domain {
            nx: self.nx,
            ny: self.ny,
            height: self.height,
            x0: self.x0,
            re: 1. / NU,
            reservoir: SstInflow { k: 0., omega: 100. },
            lid: false,
            momentum: MomentumTransport::Centered,
            matched: true,
        }
        .flow(1., None)?;
        let [dx, dy, _] = flow.state().geometry().spacing();
        let solution = Blasius::new(NU, 1.);
        let field = |axis, p| solution.face(axis, p, self.x0, dx, dy);
        if self.start == "plug" {
            flow.initialize_velocity(|axis, _| if axis == Axis::X { 1. } else { 0. })?;
        } else if self.x0 == 0. {
            flow.initialize_velocity(field)?;
        } else {
            flow.initialize_profiled_inlet(Axis::X, false, field, |axis, p| {
                if axis == Axis::Y && self.start == "similarity" {
                    solution.velocity(self.x0, p[1] as f64 * dy)[1]
                } else {
                    0.
                }
            })?;
        }
        Ok(flow)
    }

    fn run(&self, out: &mut impl Write) -> Result<()> {
        let mut flow = self.flow()?;
        let mut dt = self.dt_max;
        writeln!(
            out,
            "nx,ny,height,x0,dt_max,start,time,steps,dt_min,dt_peak,div_max,change,transport,pressure,normal,shear,constrained_shear,dual,dual_shift,residual,closure,x_index,y_index,u,v,p"
        )?;
        for sample in 1..=self.samples {
            let end = 0.5 * sample as f64;
            let mut total = Impulse::default();
            let (mut min, mut peak, mut div) = (self.dt_max, 0_f64, 0_f64);
            while flow.state().time() < end {
                let remaining = end - flow.state().time();
                let request = output_step(remaining, dt);
                let before = Before::measure(&flow, NU);
                let (step, audit) = flow.step_with_open_momentum(request, |_| false)?;
                let balance = flow.report().ok_or("missing SST report")?;
                if balance.k.after != 0. || balance.strain_production != 0. {
                    return Err("laminar control produced turbulent kinetic energy".into());
                }
                total += before.finish(&flow, &step, &audit);
                min = min.min(step.dt);
                peak = peak.max(step.dt);
                div = div.max(step.projection.actual_divergence_max);
                if step.dt < request || request == dt && step.dt < remaining {
                    dt = (step.dt * if step.attempts > 1 { 0.9 } else { 1.01 }).min(self.dt_max);
                }
            }
            let state = flow.state();
            let grid = state.geometry();
            let pressure = state.pressure().ok_or("missing pressure")?;
            let meta = format!(
                "{},{},{},{},{},{},{},{},{min},{peak},{div},{},{},{},{},{},{},{},{},{},{}",
                self.nx,
                self.ny,
                self.height,
                self.x0,
                self.dt_max,
                self.start,
                state.time(),
                state.generation(),
                total.change,
                total.transport,
                total.pressure,
                total.normal,
                total.shear,
                total.constrained_shear,
                total.dual,
                total.dual_shift,
                total.residual(),
                total.closure()
            );
            for i in 0..self.nx {
                for j in 0..self.ny {
                    let (mut u, mut v, mut p) = (0., 0., 0.);
                    for z in 0..NZ {
                        let face = |axis, x, y| {
                            state.velocity(axis)[grid.face_index(axis, [x, y, z]).unwrap()]
                        };
                        u += 0.5 * (face(Axis::X, i, j) + face(Axis::X, i + 1, j)) / NZ as f64;
                        v += 0.5 * (face(Axis::Y, i, j) + face(Axis::Y, i, j + 1)) / NZ as f64;
                        p += pressure[grid.cell_index([i, j, z]).unwrap()] / NZ as f64;
                    }
                    writeln!(out, "{meta},{i},{j},{u},{v},{p}")?;
                }
            }
            eprintln!(
                "t={end} steps={} wall={} N·s closure={} N·s",
                state.generation(),
                total.shear,
                total.closure()
            );
            out.flush()?;
        }
        Ok(())
    }
}

fn main() -> Result<()> {
    Case::parse()?.run(&mut BufWriter::new(std::io::stdout().lock()))
}

#[test]
fn both_entrances_reconcile_with_the_staggered_impulse() {
    for (x0, start) in [
        (0., "plug"),
        (0., "similarity"),
        (0.25, "similarity"),
        (0.25, "normal"),
    ] {
        let case = Case {
            nx: 12,
            ny: 16,
            x0,
            height: 0.08,
            dt_max: 0.002,
            samples: 1,
            start: start.into(),
        };
        let mut flow = case.flow().unwrap();
        for _ in 0..5 {
            let before = Before::measure(&flow, NU);
            let (step, audit) = flow
                .step_with_open_momentum(case.dt_max, |_| false)
                .unwrap();
            let q = before.finish(&flow, &step, &audit);
            assert!(q.closure().abs() < 1e-14, "{q:?}");
            assert!((q.dual - q.transport - q.dual_shift).abs() < 1e-14, "{q:?}");
            assert!(q.constrained_shear < 0.);
            assert!((q.constrained_shear - audit.constrained_shear_ns[0]).abs() < 1e-16);
            assert!((q.residual() - audit.residual_ns[0]).abs() < 1e-16);
            assert_eq!(flow.report().unwrap().k.after, 0.);
        }
    }
}
