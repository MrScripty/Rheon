//! SST-2003m downstream of a single prescribed turbulent boundary layer.
//! One metre and 1 m/s are fixed reference scales, including on longer grids.
#[path = "../voxel_plate_common/mod.rs"]
mod common;
mod history;

use common::{Domain, Result, output_step};
use history::History;
use rheon::{
    Axis,
    voxel_material::{MAX_VOXEL_AXIS_CELLS, MomentumTransport, OpenSstSimulation, SstInflow},
};
use std::fs::File;
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};

const USAGE: &str =
    "voxel_sst_developing PROFILE.csv NEW_DIR NX LENGTH DT_MAX SAMPLES MODE K_SCALE OMEGA_SCALE
Each sample spans 0.5 s. Modes are profile, flat, flush, normal, donor, limited.
Scale factors change only the profiled inlet, never the initial field.";
const UNIFORM: SstInflow = SstInflow {
    k: 0.00015,
    omega: 100.,
};
const OUTSIDE: SstInflow = SstInflow {
    k: 1e-8,
    omega: 10.,
};

struct Layer {
    u: f64,
    v_high: f64,
    turbulence: SstInflow,
}

struct Profile {
    height: f64,
    re: f64,
    layers: Vec<Layer>,
}

fn positive(x: f64) -> bool {
    x.is_normal() && x > 0.
}

impl Profile {
    fn read(reader: impl Read) -> Result<Self> {
        let mut raw = String::new();
        let limit = 128 * 1024;
        reader.take(limit + 1).read_to_string(&mut raw)?;
        let mut rows = raw.lines();
        if raw.len() as u64 > limit || rows.next() != Some("ny,height,re_l,j,u,v_high,k,omega") {
            return Err("invalid profile header or size".into());
        }
        let mut config = None;
        let mut layers = Vec::new();
        for (index, row) in rows.enumerate() {
            let mut fields = row.split(',');
            let mut next = || fields.next().ok_or("missing layer field");
            let ny = next()?.parse::<usize>()?;
            let height = next()?.parse()?;
            let re = next()?.parse()?;
            let j = next()?.parse::<usize>()?;
            let u = next()?.parse()?;
            let v_high = next()?.parse::<f64>()?;
            let k = next()?.parse::<f64>()?;
            let omega = next()?.parse()?;
            let metadata = (ny, height, re);
            if !(4..=MAX_VOXEL_AXIS_CELLS).contains(&ny)
                || j != index
                || j >= ny
                || fields.next().is_some()
                || *config.get_or_insert(metadata) != metadata
                || ![height, re, u, omega].into_iter().all(positive)
                || !(k == 0. || positive(k))
                || !v_high.is_finite()
            {
                return Err(format!("invalid profile layer {index}").into());
            }
            layers.push(Layer {
                u,
                v_high,
                turbulence: SstInflow { k, omega },
            });
        }
        let (ny, height, re) = config.ok_or("empty profile")?;
        if layers.len() != ny {
            return Err("incomplete inlet".into());
        }
        Ok(Self { height, re, layers })
    }
}

struct Case {
    profile: Profile,
    out: PathBuf,
    nx: usize,
    length: f64,
    limit: f64,
    samples: u32,
    mode: String,
    k_scale: f64,
    omega_scale: f64,
}

impl Case {
    fn parse() -> Result<Self> {
        let mut args = std::env::args().skip(1);
        let mut next = || args.next().ok_or(USAGE);
        let file = next()?;
        let out = next()?.into();
        let nx = next()?.parse()?;
        let length = next()?.parse()?;
        let limit = next()?.parse()?;
        let samples = next()?.parse()?;
        let mode = next()?;
        let k_scale = next()?.parse()?;
        let omega_scale = next()?.parse()?;
        if args.next().is_some()
            || ![length, limit, k_scale, omega_scale]
                .into_iter()
                .all(positive)
            || samples == 0
            || !matches!(
                mode.as_str(),
                "profile" | "flat" | "flush" | "normal" | "donor" | "limited"
            )
            || mode == "flat" && (k_scale != 1. || omega_scale != 1.)
        {
            return Err(USAGE.into());
        }
        let profile = Profile::read(File::open(file)?)?;
        Ok(Self {
            profile,
            out,
            nx,
            length,
            limit,
            samples,
            mode,
            k_scale,
            omega_scale,
        })
    }

    fn initial(&self, layer: &Layer) -> SstInflow {
        if self.mode == "flush" {
            UNIFORM
        } else {
            layer.turbulence
        }
    }

    fn incoming(&self, layer: &Layer) -> SstInflow {
        if self.mode == "flat" {
            UNIFORM
        } else {
            SstInflow {
                k: layer.turbulence.k * self.k_scale,
                omega: layer.turbulence.omega * self.omega_scale,
            }
        }
    }

    fn transverse(&self, layer: &Layer) -> f64 {
        if self.mode == "normal" {
            0.
        } else {
            layer.v_high
        }
    }

    fn flow(&self) -> Result<OpenSstSimulation> {
        let rows = &self.profile.layers;
        for layer in rows {
            let q = self.incoming(layer);
            if !positive(q.omega) || !(positive(q.k) || layer.turbulence.k == 0. && q.k == 0.) {
                return Err("scaled turbulence profile outside representable range".into());
            }
        }
        let initial: Vec<_> = rows.iter().map(|q| self.initial(q)).collect();
        let mut flow = Domain {
            nx: self.nx,
            ny: rows.len(),
            height: self.profile.height,
            x0: 0.,
            re: self.profile.re,
            reservoir: OUTSIDE,
            lid: false,
            momentum: match self.mode.as_str() {
                "donor" => MomentumTransport::DonorCell,
                "limited" => MomentumTransport::LimitedLinear,
                _ => MomentumTransport::Centered,
            },
            matched: true,
        }
        .flow(self.length, Some(&initial))?;
        // Constant in X at startup. V on the advective trace is separate
        // from the interior V field, which initially has zero divergence.
        flow.initialize_profiled_inlet(
            Axis::X,
            false,
            |a, p| if a == Axis::X { rows[p[1]].u } else { 0. },
            |a, p| {
                if a == Axis::Y && p[1] != 0 {
                    self.transverse(&rows[p[1] - 1])
                } else {
                    0.
                }
            },
        )?;
        flow.set_inflow_profile(Axis::X, false, |p| self.incoming(&rows[p[1]]))?;
        Ok(flow)
    }

    fn write_inlet(&self) -> Result<()> {
        let mut out = output(&self.out, "inlet.csv")?;
        writeln!(
            out,
            "nx,ny,height,length,re_l,dt_max,samples,mode,k_scale,omega_scale,j,u,v_high,k_initial,omega_initial,k_in,omega_in"
        )?;
        for (j, layer) in self.profile.layers.iter().enumerate() {
            let initial = self.initial(layer);
            let incoming = self.incoming(layer);
            writeln!(
                out,
                "{},{},{},{},{},{},{},{},{},{},{j},{},{},{},{},{},{}",
                self.nx,
                self.profile.layers.len(),
                self.profile.height,
                self.length,
                self.profile.re,
                self.limit,
                self.samples,
                self.mode,
                self.k_scale,
                self.omega_scale,
                layer.u,
                self.transverse(layer),
                initial.k,
                initial.omega,
                incoming.k,
                incoming.omega
            )?;
        }
        out.flush()?;
        Ok(())
    }

    fn run(&self) -> Result<()> {
        let mut flow = self.flow()?;
        std::fs::create_dir(&self.out)?;
        self.write_inlet()?;
        let mut history = History::new(&self.out)?;
        let mut dt = self.limit;
        for sample in 1..=self.samples {
            let end = sample as f64 * 0.5;
            while flow.state().time() < end {
                let remaining = end - flow.state().time();
                let request = output_step(remaining, dt);
                let (step, audit) = flow.step_with_open_momentum(request, |_| false)?;
                history.step(&flow, &step, &audit)?;
                if step.dt < request || request == dt && step.dt < remaining {
                    dt = (step.dt * if step.attempts > 1 { 0.9 } else { 1.01 }).min(self.limit);
                }
            }
            history.snapshot(&flow)?;
            eprintln!("end={end} steps={} next_dt={dt}", flow.state().generation());
        }
        Ok(())
    }
}

fn output(dir: &Path, name: &str) -> Result<BufWriter<File>> {
    Ok(BufWriter::new(File::create_new(dir.join(name))?))
}

fn main() -> Result<()> {
    Case::parse()?.run()
}

#[cfg(test)]
mod tests;
