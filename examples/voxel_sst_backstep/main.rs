//! Numerical screening of a backward-facing step with a prescribed inlet.
//! H, reference speed, density and span are one in SI. One snapshot per second.
//! Use a new directory for each run. A failed run may leave partial diagnostics.
#[allow(dead_code)]
#[path = "../voxel_plate_common/mod.rs"]
mod common;
mod history;

use common::{NZ, Result, output_step};
use history::History;
use rheon::{
    Axis, GridGeometry, PressureSettings,
    voxel_material::{
        BackwardStep, MAX_VOXEL_AXIS_CELLS, MaterialProperties, MomentumTransport,
        OpenSstSimulation, PressureBackend, SstInflow, VoxelMaterialConfig,
    },
};
use std::{
    fs::File,
    io::{Read, Write},
    path::PathBuf,
};

const USAGE: &str = "voxel_sst_backstep INLET.csv NEW_DIR X_PER_H DOWNSTREAM_H DT_MAX SAMPLES limited|centered|donor [cuda]";
const NU: f64 = 1. / 36000.;
const OUTSIDE: SstInflow = SstInflow {
    k: 1e-6,
    omega: 10.,
};

#[derive(Clone, Copy)]
struct Layer {
    u: f64,
    v_high: f64,
    sst: SstInflow,
}

// Index directly by global j. The lower metre is quiescent downstream
// of the riser and ignored by the solver upstream of it.
struct Profile {
    n: usize,
    rows: Vec<Layer>,
    raw: String,
}

impl Profile {
    fn read(reader: impl Read) -> Result<Self> {
        let mut raw = String::new();
        let limit = 128 * 1024;
        reader.take(limit + 1).read_to_string(&mut raw)?;
        let mut lines = raw.lines();
        if raw.len() as u64 > limit || lines.next() != Some("n,j,u,v_high,k,omega") {
            return Err("invalid inlet header or size".into());
        }
        let mut n = 0;
        let mut rows = Vec::new();
        for line in lines {
            let mut fields = line.split(',');
            let mut next = || fields.next().ok_or("missing inlet field");
            let count = next()?.parse::<usize>()?;
            let j = next()?.parse::<usize>()?;
            let u = next()?.parse::<f64>()?;
            let v_high = next()?.parse::<f64>()?;
            let k = next()?.parse::<f64>()?;
            let omega = next()?.parse::<f64>()?;
            if rows.is_empty() {
                if !(1..=MAX_VOXEL_AXIS_CELLS / 9).contains(&count) {
                    return Err("unsupported inlet resolution".into());
                }
                n = count;
                rows.resize(
                    n,
                    Layer {
                        u: 0.,
                        v_high: 0.,
                        sst: OUTSIDE,
                    },
                );
            }
            if fields.next().is_some()
                || count != n
                || j != rows.len()
                || j >= 9 * n
                || ![u, v_high, k, omega].into_iter().all(f64::is_finite)
                || u < 0.
                || k < 0.
                || omega <= 0.
                || (j + 1 == 9 * n && v_high != 0.)
            {
                return Err(format!("invalid inlet layer {j}").into());
            }
            rows.push(Layer {
                u,
                v_high,
                sst: SstInflow { k, omega },
            });
        }
        if rows.len() != 9 * n || !rows.iter().any(|row| row.u > 0.) {
            return Err("incomplete inlet or no positive inflow".into());
        }
        Ok(Self { n, rows, raw })
    }

    fn imposed_flux(&self) -> f64 {
        self.rows.iter().map(|row| row.u).sum::<f64>() / self.n as f64
    }
}

struct Case {
    inlet: Profile,
    dir: PathBuf,
    x_per_h: usize,
    downstream: usize,
    limit: f64,
    samples: u32,
    mode: String,
    backend: PressureBackend,
}

impl Case {
    fn parse() -> Result<Self> {
        let mut args = std::env::args().skip(1);
        let mut next = || args.next().ok_or(USAGE);
        let input = next()?;
        let dir = next()?.into();
        let x_per_h = next()?.parse::<usize>()?;
        let downstream = next()?.parse::<usize>()?;
        let limit = next()?.parse::<f64>()?;
        let samples = next()?.parse()?;
        let mode = next()?;
        let backend = match args.next().as_deref() {
            None => PressureBackend::Multigrid,
            Some("cuda") => PressureBackend::CudaMultigrid,
            _ => return Err(USAGE.into()),
        };
        if args.next().is_some()
            || samples == 0
            || !limit.is_normal()
            || limit <= 0.
            || x_per_h == 0
            || downstream == 0
            || downstream
                .checked_add(4)
                .and_then(|h| h.checked_mul(x_per_h))
                .is_none_or(|nx| nx > MAX_VOXEL_AXIS_CELLS)
        {
            return Err(USAGE.into());
        }
        let inlet = Profile::read(File::open(input)?)?;
        Ok(Self {
            inlet,
            dir,
            x_per_h,
            downstream,
            limit,
            samples,
            mode,
            backend,
        })
    }

    fn flow(&self) -> Result<OpenSstSimulation> {
        let momentum = match self.mode.as_str() {
            "limited" => MomentumTransport::LimitedLinear,
            "centered" => MomentumTransport::Centered,
            "donor" => MomentumTransport::DonorCell,
            _ => return Err(USAGE.into()),
        };
        let rows = &self.inlet.rows;
        let nx = (4 + self.downstream) * self.x_per_h;
        let grid = GridGeometry::new(
            [u64::try_from(nx)?, u64::try_from(rows.len())?, NZ as u64],
            [
                1. / self.x_per_h as f64,
                1. / self.inlet.n as f64,
                1. / NZ as f64,
            ],
            [-4., 0., 0.],
        )?;
        let mut k = vec![0.; grid.cell_len()];
        let mut omega = vec![0.; grid.cell_len()];
        for (line, (ks, ws)) in k.chunks_mut(nx).zip(omega.chunks_mut(nx)).enumerate() {
            let layer = rows[line % rows.len()].sst;
            ks.fill(layer.k);
            ws.fill(layer.omega);
        }
        let mut flow = OpenSstSimulation::new_with_backward_step(
            grid,
            VoxelMaterialConfig {
                gravity: [0.; 3],
                pressure: PressureSettings {
                    relative_residual: 1e-9,
                    absolute_residual: 1e-13,
                    divergence_limit: 1e-7,
                    max_iterations: 12000,
                },
                memory_limit: 512 << 20,
            },
            BackwardStep {
                lip: 4 * self.x_per_h,
                height: self.inlet.n,
                fluid: MaterialProperties::new(1., NU)?,
                inlet_speed_m_s: 1.,
                outlet_pressure_pa: 0.,
                inlet: OUTSIDE,
                outlet: OUTSIDE,
                momentum,
                pressure_backend: self.backend,
            },
            &k,
            &omega,
        )?;
        flow.initialize_profiled_inlet(
            Axis::X,
            false,
            |a, p| if a == Axis::X { rows[p[1]].u } else { 0. },
            |a, p| {
                if a == Axis::Y && p[1] > self.inlet.n {
                    rows[p[1] - 1].v_high
                } else {
                    0.
                }
            },
        )?;
        flow.set_inflow_profile(Axis::X, false, |p| rows[p[1]].sst)?;
        Ok(flow)
    }

    fn run(self) -> Result<()> {
        let mut flow = self.flow()?;
        std::fs::create_dir(&self.dir)?;
        File::create_new(self.dir.join("inlet.csv"))?.write_all(self.inlet.raw.as_bytes())?;
        let mut history = History::new(&self)?;
        let mut dt = self.limit;
        for sample in 1..=self.samples {
            let end = f64::from(sample);
            while flow.state().time() < end {
                let remaining = end - flow.state().time();
                let request = output_step(remaining, dt);
                let (step, audit, loads) = flow.step_with_wall_loads(request, |_| false)?;
                history.record(&flow, &step, &audit, &loads, flow.state().time() == end)?;
                if step.dt < request || request == dt && step.dt < remaining {
                    dt = (step.dt * if step.attempts > 1 { 0.9 } else { 1.01 }).min(self.limit);
                }
            }
            eprintln!(
                "t={end} s, steps={}, next dt={dt} s",
                flow.state().generation()
            );
        }
        Ok(())
    }
}

fn main() -> Result<()> {
    Case::parse()?.run()
}

#[cfg(test)]
mod tests {
    use super::*;

    const INPUT: &str = "n,j,u,v_high,k,omega
1,1,0.5,0.01,0.003,2
1,2,1,0,0.001,4
1,3,1,0,0.001,4
1,4,1,0,0.001,4
1,5,1,0,0.001,4
1,6,1,0,0.001,4
1,7,1,0,0.001,4
1,8,1,0,0.001,4
";

    #[test]
    fn rejects_invalid_rows_before_startup() {
        assert!(Profile::read(INPUT.as_bytes()).is_ok());
        for bad in [
            INPUT.replace("1,1,0.5", "1,0,0.5"),
            INPUT.replace("1,8,1,0,", "1,8,1,0.1,"),
            INPUT.replace("0.003", "NaN"),
            INPUT.replace("0.003,2", "0.003,0"),
            INPUT.replace("1,8,1,0,0.001,4\n", ""),
        ] {
            assert!(Profile::read(bad.as_bytes()).is_err());
        }
    }

    #[test]
    fn inlet_fluxes_use_wet_layers_and_wet_volume() -> Result<()> {
        let case = Case {
            inlet: Profile::read(INPUT.as_bytes())?,
            dir: PathBuf::new(),
            x_per_h: 2,
            downstream: 2,
            limit: 0.01,
            samples: 1,
            mode: "limited".to_owned(),
            backend: PressureBackend::Multigrid,
        };
        let mut flow = case.flow()?;
        let (k, omega) = flow.fields();
        let lower = flow.state().geometry().cell_index([8, 0, 0]).unwrap();
        assert_eq!((k[lower], omega[lower]), (1e-6, 10.));
        let (step, _, _) = flow.step_with_wall_loads(case.limit, |_| false)?;
        let report = flow.report().unwrap();
        let [low, high] = step.transport.open_exchange[0];
        assert!((low.volume_in_m3[1] - 7.5 * step.dt).abs() < 1e-13);
        let reverse = high.volume_in_m3[1];
        // Wet volume is 4 × 8 + 2 × 9 cubic metres.
        let k_in = (step.dt * (0.5 * 0.003 + 7. * 0.001) + reverse * 1e-6) / 50.;
        let omega_in = (step.dt * (0.5 * 2. + 7. * 4.) + reverse * 10.) / 50.;
        assert!((report.k.inflow - k_in).abs() < 1e-15);
        assert!((report.omega.inflow - omega_in).abs() < 1e-13);
        Ok(())
    }
}
