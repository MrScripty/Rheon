//! Uniform-grid SST-2003m flat plate. U∞, L and density are one in SI.
//! Sample the accepted state separately from the interval wall force.
mod voxel_plate_common;
use rheon::{
    Axis,
    voxel_material::{MomentumTransport, OpenSstSimulation, SstInflow},
};
use std::io::{BufWriter, Write};
use voxel_plate_common::{Domain, NZ, Result, output_step};

const USAGE: &str = "voxel_sst_plate NX NY HEIGHT RE_L K_INF OMEGA_INF DT_MAX SAMPLES [--lid] [--donor] [--matched]\nOne snapshot every 0.5 s. Use --lid for a free-slip top, otherwise pressure.";

struct Plate {
    nx: usize,
    ny: usize,
    height: f64,
    re: f64,
    reservoir: SstInflow,
    limit: f64,
    samples: u32,
    lid: bool,
    donor: bool,
    matched: bool,
}

impl Plate {
    fn parse() -> Result<Self> {
        let mut args = std::env::args().skip(1);
        let mut next = || args.next().ok_or(USAGE);
        let nx = next()?.parse()?;
        let ny = next()?.parse()?;
        let height = next()?.parse()?;
        let re = next()?.parse()?;
        let k = next()?.parse()?;
        let omega = next()?.parse()?;
        let limit = next()?.parse()?;
        let samples = next()?.parse()?;
        let (mut lid, mut donor, mut matched) = (false, false, false);
        for flag in args {
            match flag.as_str() {
                "--lid" if !lid => lid = true,
                "--donor" if !donor => donor = true,
                "--matched" if !matched => matched = true,
                _ => return Err(USAGE.into()),
            }
        }
        if samples == 0
            || [height, re, limit]
                .into_iter()
                .any(|v: f64| !v.is_normal() || v <= 0.)
        {
            return Err(USAGE.into());
        }
        Ok(Self {
            nx,
            ny,
            height,
            re,
            reservoir: SstInflow { k, omega },
            limit,
            samples,
            lid,
            donor,
            matched,
        })
    }

    fn flow(&self) -> Result<OpenSstSimulation> {
        let mut flow = Domain {
            nx: self.nx,
            ny: self.ny,
            height: self.height,
            x0: 0.,
            re: self.re,
            reservoir: self.reservoir,
            lid: self.lid,
            momentum: if self.donor {
                MomentumTransport::DonorCell
            } else {
                MomentumTransport::Centered
            },
            matched: self.matched,
        }
        .flow(1., None)?;
        flow.initialize_velocity(|axis, _| if axis == Axis::X { 1. } else { 0. })?;
        Ok(flow)
    }

    fn run(&self, out: &mut impl Write) -> Result<()> {
        let mut flow = self.flow()?;
        let mut dt = self.limit;
        writeln!(
            out,
            "nx,ny,height,re_l,k_inf,omega_inf,dt_max,lid,donor,time,steps,retries,dt_min,dt_peak,div_max,courant,k_defect,omega_defect,work,molecular,uncapped,produced,k_in,k_out,k_wall,k_sink,k_before,k_after,wall_drag,x_index,y_index,u,v,k,omega,p,matched"
        )?;
        for sample in 1..=self.samples {
            let end = 0.5 * sample as f64;
            let mut retries = 0;
            let (mut min, mut peak, mut div, mut courant) = (self.limit, 0_f64, 0_f64, 0_f64);
            let (mut kd, mut wd) = (0_f64, 0_f64);
            let (mut work, mut molecular, mut uncapped, mut produced) = (0., 0., 0., 0.);
            let (mut inlet, mut outlet, mut wall, mut sink) = (0., 0., 0., 0.);
            let mut initial = None;
            while flow.state().time() < end {
                let remaining = end - flow.state().time();
                let requested = output_step(remaining, dt);
                let step = flow.step(requested, |_| false)?;
                let r = flow.report().ok_or("missing SST report")?;
                initial.get_or_insert(r.k.before);
                retries += step.attempts - 1;
                min = min.min(step.dt);
                peak = peak.max(step.dt);
                div = div.max(step.projection.actual_divergence_max);
                courant = courant.max(r.courant);
                kd = kd.max(r.k.defect);
                wd = wd.max(r.omega.defect);
                work += r.bulk_work;
                molecular += r.molecular_bulk_work;
                uncapped += r.strain_production;
                produced += r.k.production;
                inlet += r.k.inflow;
                outlet += r.k.outflow;
                wall += r.k.wall;
                sink += r.k.destruction;
                if step.dt < requested || requested == dt && step.dt < remaining {
                    dt = (step.dt * if step.attempts > 1 { 0.9 } else { 1.01 }).min(self.limit);
                }
            }
            let step = flow.last_report().ok_or("missing time step")?;
            let r = flow.report().ok_or("missing SST report")?;
            let drag = step.viscosity.domain_wall_force_n[1][0][0];
            let state = flow.state();
            let g = state.geometry();
            let (k, omega) = flow.fields();
            let pressure = state.pressure().ok_or("missing pressure")?;
            let metadata = format!(
                "{},{},{},{},{},{},{},{},{},{},{},{retries},{min},{peak},{div},{courant},{kd},{wd},{work},{molecular},{uncapped},{produced},{inlet},{outlet},{wall},{sink},{},{},{drag}",
                self.nx,
                self.ny,
                self.height,
                self.re,
                self.reservoir.k,
                self.reservoir.omega,
                self.limit,
                self.lid,
                self.donor,
                state.time(),
                state.generation(),
                initial.unwrap(),
                r.k.after
            );
            for i in 0..self.nx {
                for j in 0..self.ny {
                    let mut mean = [0.; 5];
                    for z in 0..NZ {
                        let cell = g.cell_index([i, j, z]).unwrap();
                        let face = |a, x, y| state.velocity(a)[g.face_index(a, [x, y, z]).unwrap()];
                        let u = 0.5 * (face(Axis::X, i, j) + face(Axis::X, i + 1, j));
                        let v = 0.5 * (face(Axis::Y, i, j) + face(Axis::Y, i, j + 1));
                        for (q, value) in
                            mean.iter_mut()
                                .zip([u, v, k[cell], omega[cell], pressure[cell]])
                        {
                            *q += value / NZ as f64;
                        }
                    }
                    let [u, v, k, omega, p] = mean;
                    writeln!(
                        out,
                        "{metadata},{i},{j},{u},{v},{k},{omega},{p},{}",
                        self.matched
                    )?;
                }
            }
            eprintln!(
                "time={end} steps={} drag={drag} max_Co={courant}",
                state.generation()
            );
            out.flush()?;
        }
        Ok(())
    }
}

fn main() -> Result<()> {
    Plate::parse()?.run(&mut BufWriter::new(std::io::stdout().lock()))
}

#[test]
fn decimal_time_limits_do_not_leave_a_tiny_final_step() {
    for dt in [0.0025, 0.005, 0.00625, 0.01] {
        let mut time = 0.;
        for i in 1..=8 {
            let end = 0.5 * i as f64;
            while time < end {
                let step = output_step(end - time, dt);
                assert!(step <= dt && step > 0.49 * dt);
                time += step;
            }
            assert_eq!(time, end);
        }
    }
}
