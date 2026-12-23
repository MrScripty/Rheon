//! Graded counterpart of voxel_sst_developing at unit scale factors.
//! Momentum transport defaults to donor and optionally uses limited
//! reconstruction. tools/plate_graded.py supplies the inlet and reads
//! the final field. The reference scales are one metre and 1 m/s.
use rheon::{
    Axis,
    voxel_material::{
        ChannelSstBalance, MAX_VOXEL_AXIS_CELLS, MaterialProperties, SstInflow,
        layered::{Duct, LayeredReport, LayeredSstSimulation, Profile, TopOpening},
    },
};
use std::{
    fs::File,
    io::{self, BufWriter, Read, Write},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const USAGE: &str = "voxel_graded_sst INLET.csv NX LENGTH END_S DT [donor|limited]";
const NZ: usize = 4;
const DZ: f64 = 0.01;
const DIV_LIMIT: f64 = 1e-7;
const OUTSIDE: SstInflow = SstInflow {
    k: 1e-8,
    omega: 10.,
};

fn positive(x: f64) -> bool {
    x.is_normal() && x > 0.
}

struct Inlet {
    re: f64,
    y: Vec<f64>,
    u: Vec<f64>,
    v: Vec<f64>,
    scalars: Vec<SstInflow>,
}

impl Inlet {
    fn read(reader: impl Read) -> Result<Self> {
        const LIMIT: u64 = 128 * 1024;
        let mut raw = String::new();
        reader.take(LIMIT + 1).read_to_string(&mut raw)?;
        let mut rows = raw.lines();
        if raw.len() as u64 > LIMIT
            || rows.next() != Some("ny,height,re_l,j,lo,hi,u,v_high,k,omega")
        {
            return Err("invalid graded inlet header or size".into());
        }
        let mut config = None;
        let mut y = vec![0.];
        let mut u = Vec::new();
        let mut v = vec![0.];
        let mut scalars = Vec::new();
        for (index, row) in rows.enumerate() {
            let mut fields = row.split(',');
            let mut next = || fields.next().ok_or("missing inlet field");
            let ny = next()?.parse::<usize>()?;
            let height = next()?.parse()?;
            let re = next()?.parse()?;
            let j = next()?.parse::<usize>()?;
            let lo = next()?.parse::<f64>()?;
            let hi = next()?.parse::<f64>()?;
            let speed = next()?.parse()?;
            let v_high = next()?.parse::<f64>()?;
            let k = next()?.parse()?;
            let omega = next()?.parse()?;
            let metadata = (ny, height, re);
            if !(4..=MAX_VOXEL_AXIS_CELLS).contains(&ny)
                || fields.next().is_some()
                || j != index
                || j >= ny
                || *config.get_or_insert(metadata) != metadata
                || lo != y[index]
                || !positive(0.5 * (hi - lo))
                || hi > height
                || ![height, re, speed, omega].into_iter().all(positive)
                || !positive(1. / re)
                || !v_high.is_finite()
                || !(k == 0. || positive(k))
            {
                return Err(format!("invalid graded inlet layer {index}").into());
            }
            y.push(hi);
            u.push(speed);
            v.push(v_high);
            scalars.push(SstInflow { k, omega });
        }
        let (ny, height, re) = config.ok_or("empty graded inlet")?;
        if u.len() != ny || y[ny] != height {
            return Err("incomplete graded inlet".into());
        }
        Ok(Self {
            re,
            y,
            u,
            v,
            scalars,
        })
    }
}

struct Case {
    inlet: Inlet,
    nx: usize,
    length: f64,
    end: f64,
    dt: f64,
    limited: bool,
}

fn limited_mode(mut args: impl Iterator<Item = String>) -> Result<bool> {
    match (args.next().as_deref(), args.next()) {
        (None | Some("donor"), None) => Ok(false),
        (Some("limited"), None) => Ok(true),
        _ => Err(USAGE.into()),
    }
}

impl Case {
    fn parse() -> Result<Self> {
        let mut args = std::env::args().skip(1);
        let mut next = || args.next().ok_or(USAGE);
        let file = next()?;
        let nx = next()?.parse()?;
        let length = next()?.parse()?;
        let end = next()?.parse()?;
        let dt = next()?.parse()?;
        let limited = limited_mode(args)?;
        Ok(Self {
            inlet: Inlet::read(File::open(file)?)?,
            nx,
            length,
            end,
            dt,
            limited,
        })
    }

    fn flow(&self) -> Result<LayeredSstSimulation> {
        if !(4..=MAX_VOXEL_AXIS_CELLS).contains(&self.nx)
            || ![self.length, self.end, self.dt].into_iter().all(positive)
            || !positive(self.length / self.nx as f64)
            || self.end / self.dt > u32::MAX as f64
        {
            return Err(USAGE.into());
        }
        let q = &self.inlet;
        // U, k, and omega fill all X columns at startup. Incoming V is
        // an advective trace only, including the upper corner half-cell.
        let mut flow = LayeredSstSimulation::new_with_pressure_top(
            Duct {
                nx: self.nx,
                nz: NZ,
                dx: self.length / self.nx as f64,
                dz: DZ,
                y: &q.y,
                fluid: MaterialProperties::new(1., 1. / q.re)?,
                free_lid: true,
                developed: false,
                backflow: OUTSIDE,
            },
            Profile {
                u: &q.u.repeat(NZ),
                v: &q.v.repeat(NZ),
                w: &vec![0.; q.u.len() * NZ],
                scalars: &q.scalars.repeat(NZ),
                pressure_drop_per_m: 0.,
            },
            TopOpening {
                backflow: OUTSIDE,
                tangential: None,
            },
            512 << 20,
        )?;
        if self.limited {
            flow.enable_limited_momentum()?;
        }
        Ok(flow)
    }

    fn run(&self, out: &mut impl Write, diagnostics: &mut impl Write) -> Result<()> {
        let mut flow = self.flow()?;
        let mut log = History::default();
        let mut time = 0.;
        while time < self.end {
            // Independent nominal endpoints avoid a spurious tiny final
            // interval after repeated floating-point addition.
            let next = (log.steps + 1) as f64 * self.dt;
            let target = if self.end - next <= 4. * f64::EPSILON * self.end {
                self.end
            } else {
                next
            };
            let dt = target - time;
            if !positive(dt) || time + dt != target {
                return Err("unrepresentable graded SST interval".into());
            }
            // Explicit transport uses the field at the start of the step.
            let u = flow.velocity(Axis::X);
            for (row, faces) in u.chunks_exact(self.nx + 1).enumerate() {
                let y = flow.y_faces();
                let j = row % self.inlet.u.len();
                log.x_backflow += (-faces[self.nx]).max(0.) * dt * DZ * (y[j + 1] - y[j]);
            }
            let r = flow.advance(dt, DIV_LIMIT, || false)?;
            if r.time_s != target {
                return Err("unexpected graded SST clock".into());
            }
            log.add(r)?;
            time = r.time_s;
        }
        log.write(diagnostics)?;
        self.snapshot(&flow, time, out)
    }

    fn snapshot(&self, flow: &LayeredSstSimulation, time: f64, out: &mut impl Write) -> Result<()> {
        let (nx, ny, length, re) = (self.nx, self.inlet.u.len(), self.length, self.inlet.re);
        let y = flow.y_faces();
        let (x, y_speed) = (flow.velocity(Axis::X), flow.velocity(Axis::Y));
        let [k, omega] = flow.turbulence();
        let pressure = flow.pressure();
        writeln!(out, "nx,ny,length,re_l,time,i,j,lo,hi,u,v,k,omega,p")?;
        for i in 0..nx {
            for j in 0..ny {
                let mut mean = [0.; 5];
                for z in 0..NZ {
                    let c = i + nx * (j + ny * z);
                    let f = i + (nx + 1) * (j + ny * z);
                    let g = i + nx * (j + (ny + 1) * z);
                    let u = 0.5 * x[f] + 0.5 * x[f + 1];
                    let v = 0.5 * y_speed[g] + 0.5 * y_speed[g + nx];
                    for (sum, q) in mean.iter_mut().zip([u, v, k[c], omega[c], pressure[c]]) {
                        *sum += q / NZ as f64;
                    }
                }
                let [u, v, k, omega, p] = mean;
                writeln!(
                    out,
                    "{nx},{ny},{length},{re},{time},{i},{j},{},{},{u},{v},{k},{omega},{p}",
                    y[j],
                    y[j + 1]
                )?;
            }
        }
        out.flush()?;
        Ok(())
    }
}

#[derive(Default)]
struct History {
    steps: u64,
    div: f64,
    momentum_cfl: f64,
    scalar_cfl: f64,
    work_error: f64,
    x_backflow: f64,
    top_backflow: f64,
    budgets: [ChannelSstBalance; 2],
}

impl History {
    fn add(&mut self, r: LayeredReport) -> Result<()> {
        let t = r.turbulence;
        self.div = self.div.max(r.max_divergence_per_s);
        self.momentum_cfl = self.momentum_cfl.max(r.advection.courant);
        self.scalar_cfl = self.scalar_cfl.max(t.courant);
        self.work_error = self
            .work_error
            .max((t.bulk_work - t.molecular_bulk_work - t.strain_production).abs());
        self.top_backflow += r.top.ok_or("missing top opening report")?.inflow_m3;
        for (total, s) in self.budgets.iter_mut().zip([t.k, t.omega]) {
            if self.steps == 0 {
                total.before = s.before;
            }
            total.after = s.after;
            total.inflow += s.inflow;
            total.outflow += s.outflow;
            total.wall += s.wall;
            total.production += s.production;
            total.destruction += s.destruction;
            total.cross_diffusion += s.cross_diffusion;
            total.defect = total.defect.max(s.defect);
        }
        self.steps += 1;
        Ok(())
    }

    fn write(&self, out: &mut impl Write) -> Result<()> {
        if ![self.work_error, self.x_backflow, self.top_backflow]
            .into_iter()
            .all(f64::is_finite)
        {
            return Err("nonfinite work or backflow diagnostic".into());
        }
        writeln!(
            out,
            "steps={} div_max={} momentum_cfl_max={} scalar_cfl_max={} work_error_max={} x_backflow_m3={} top_backflow_m3={}",
            self.steps,
            self.div,
            self.momentum_cfl,
            self.scalar_cfl,
            self.work_error,
            self.x_backflow,
            self.top_backflow
        )?;
        for (name, b) in ["k", "omega"].into_iter().zip(self.budgets) {
            let residual = b.after - b.before - b.inflow + b.outflow - b.wall - b.production
                + b.destruction
                - b.cross_diffusion;
            if !residual.is_finite() {
                return Err("nonfinite scalar budget".into());
            }
            writeln!(
                out,
                "{name} before={} after={} in={} out={} wall={} production={} destruction={} cross={} residual={residual} max_step_defect={}",
                b.before,
                b.after,
                b.inflow,
                b.outflow,
                b.wall,
                b.production,
                b.destruction,
                b.cross_diffusion,
                b.defect
            )?;
        }
        Ok(())
    }
}

fn main() -> Result<()> {
    Case::parse()?.run(
        &mut BufWriter::new(io::stdout().lock()),
        &mut io::stderr().lock(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const FEED: &str = "ny,height,re_l,j,lo,hi,u,v_high,k,omega
4,0.04,500000,0,0,0.004,0.5,0.001,0.003,150
4,0.04,500000,1,0.004,0.012,0.75,0.002,0.002,75
4,0.04,500000,2,0.012,0.024,0.9,0.003,0.001,30
4,0.04,500000,3,0.024,0.04,1,0.004,0.0001,5
";

    #[test]
    fn rejects_gaps_inconsistent_metadata_and_invalid_fields() {
        for bad in [
            FEED.replacen(",1,0.004,", ",1,0.005,", 1),
            FEED.replacen("500000", "400000", 1),
            FEED.replace(",0.04,1,", ",0.039,1,"),
            FEED.replace(",150", ",0"),
            FEED.replace(",0.003,150", ",NaN,150"),
        ] {
            assert!(Inlet::read(bad.as_bytes()).is_err(), "{bad}");
        }
    }

    fn case(args: &[&str]) -> Result<Case> {
        Ok(Case {
            inlet: Inlet::read(FEED.as_bytes())?,
            nx: 5,
            length: 1.25,
            end: 0.00025,
            dt: 0.0001,
            limited: limited_mode(args.iter().map(|s| s.to_string()))?,
        })
    }

    #[test]
    fn donor_is_the_default_and_limited_preserves_the_output_format() -> Result<()> {
        use rheon::voxel_material::MomentumTransport;
        let run = |args: &[&str], mode| -> Result<_> {
            let c = case(args)?;
            assert_eq!(c.flow()?.momentum_transport(), mode);
            let (mut fields, mut log) = (Vec::new(), Vec::new());
            c.run(&mut fields, &mut log)?;
            Ok((String::from_utf8(fields)?, String::from_utf8(log)?))
        };
        let donor = run(&[], MomentumTransport::DonorCell)?;
        assert_eq!(run(&["donor"], MomentumTransport::DonorCell)?, donor);
        let limited = run(&["limited"], MomentumTransport::LimitedLinear)?;
        assert_eq!(limited.0.lines().next(), donor.0.lines().next());
        assert_eq!(limited.0.lines().count(), donor.0.lines().count());
        assert_eq!(limited.1.lines().count(), 3);
        assert!(limited.1.starts_with("steps=3 "));
        assert!(case(&["centered"]).is_err());
        assert!(case(&["limited", "donor"]).is_err());
        Ok(())
    }

    #[test]
    fn weighted_inlet_flux_and_final_snapshot_use_actual_layers() -> Result<()> {
        let case = case(&[])?;
        let mut flow = case.flow()?;
        let t = flow.advance(case.dt, DIV_LIMIT, || false)?.turbulence;
        let factor = case.dt / (0.04 * case.length);
        let k = 0.004 * 0.5 * 0.003 + 0.008 * 0.75 * 0.002 + 0.012 * 0.9 * 0.001 + 0.016 * 0.0001;
        let omega = 0.004 * 0.5 * 150. + 0.008 * 0.75 * 75. + 0.012 * 0.9 * 30. + 0.016 * 5.;
        assert!((t.k.inflow - factor * k).abs() < 1e-12 * factor * k);
        assert!((t.omega.inflow - factor * omega).abs() < 1e-12 * factor * omega);
        let (mut fields, mut log) = (Vec::new(), Vec::new());
        case.run(&mut fields, &mut log)?;
        assert!(String::from_utf8(log)?.starts_with("steps=3 "));
        let csv = String::from_utf8(fields)?;
        let mut lines = csv.lines();
        assert_eq!(
            lines.next(),
            Some("nx,ny,length,re_l,time,i,j,lo,hi,u,v,k,omega,p")
        );
        for i in 0..case.nx {
            for j in 0..4 {
                let row = lines
                    .next()
                    .unwrap()
                    .split(',')
                    .map(str::parse::<f64>)
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                assert_eq!(row.len(), 14);
                assert_eq!(
                    &row[4..9],
                    &[
                        case.end,
                        i as f64,
                        j as f64,
                        case.inlet.y[j],
                        case.inlet.y[j + 1]
                    ]
                );
                assert!(row.into_iter().all(f64::is_finite));
            }
        }
        assert!(lines.next().is_none());
        Ok(())
    }
}
