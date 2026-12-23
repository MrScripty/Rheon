//! Periodic channel driven by -dp/dx = 1 Pa/m or a specified bulk speed.
//! voxel_turbulent_channel cpu-mg|cuda-mg|modal|cuda-fft NX NY NZ RE_TAU INIT SEED AMPLITUDE DT BLOCK_S BLOCKS [--wale=CW] [--bulk=M_S] [--full-box] [--tile-seed] [--filter=NXxNYxNZ]
//! INIT is laminar (exact discrete Poiseuille equilibrium) or rolls (perturbed wall law).
//! All samples include both periodic dimensions. Use tools/channel_compare.py for analysis.
#[path = "voxel_turbulent_channel/filter.rs"]
mod filter;
#[path = "voxel_turbulent_channel/seed.rs"]
mod seed;
#[path = "voxel_turbulent_channel/solver.rs"]
mod solver;
#[path = "voxel_turbulent_channel/statistics.rs"]
mod statistics;
use rheon::{
    Axis, GridGeometry, PressureSettings,
    voxel_material::{
        ForcedCutSimulation, MaterialPair, MaterialProperties, MomentumTransport, NoSlipWalls,
        PressureBackend, VoxelMaterialConfig, VoxelMaterialPhysics, VoxelMaterialSimulation,
    },
};
use statistics::{Snapshot, Window};
use std::{error::Error, f64::consts::TAU, io::Write};
type Result<T> = std::result::Result<T, Box<dyn Error>>;
const LIMIT: usize = usize::saturating_mul(8, 1 << 30);
const HEADER: &str = concat!(
    "backend,nx,ny,nz,re_tau,init,seed,amplitude,dt_limit_s,window_s,blocks,block,start_s,end_s,",
    "steps,retries,dt_min_s,dt_max_s,iterations,divergence_s_inv,courant,impulse_defect_ns,",
    "bulk_start,bulk_end,low_pa,high_pa,before_j,after_j,body_j,dissipation_j,explicit_j,",
    "advection_loss_j,projection_loss_j,j,y,u,v,w,uu,vv,ww,uv"
);
struct Run {
    filter: Option<[usize; 3]>,
    cw: Option<f64>,
    target: Option<f64>,
    full_box: bool,
    tile_seed: bool,
    backend: String,
    n: [usize; 3],
    re: f64,
    init: String,
    seed: u64,
    amplitude: f64,
    dt: f64,
    window: f64,
    blocks: usize,
}
impl Run {
    fn parse(args: &[String]) -> Result<Self> {
        let (args, options) = args.split_at(args.len().min(11));
        let (mut cw, mut target, mut full_box) = (None, None, false);
        let mut tile_seed = false;
        let mut filter = None;
        for opt in options {
            if let Some(v) = opt.strip_prefix("--wale=")
                && cw.is_none()
            {
                cw = Some(v.parse::<f64>()?);
            } else if let Some(v) = opt.strip_prefix("--bulk=")
                && target.is_none()
            {
                target = Some(v.parse::<f64>()?);
            } else if opt == "--full-box" && !full_box {
                full_box = true;
            } else if opt == "--tile-seed" && !tile_seed {
                tile_seed = true;
            } else if let Some(v) = opt.strip_prefix("--filter=")
                && filter.is_none()
            {
                filter = Some(filter::counts(v)?);
            } else {
                return Err(format!("Unknown or repeated option {opt}").into());
            }
        }
        let [
            backend,
            nx,
            ny,
            nz,
            re,
            init,
            seed,
            amplitude,
            dt,
            window,
            blocks,
        ] = args
        else {
            return Err("Expected cpu-mg|cuda-mg|modal|cuda-fft NX NY NZ RE_TAU laminar|rolls SEED AMPLITUDE DT BLOCK_S BLOCKS [--wale=CW] [--bulk=M_S] [--full-box] [--tile-seed] [--filter=NXxNYxNZ]".into());
        };
        let run = Self {
            filter,
            cw,
            target,
            full_box,
            tile_seed,
            backend: backend.clone(),
            n: [nx.parse()?, ny.parse()?, nz.parse()?],
            re: re.parse()?,
            init: init.clone(),
            seed: seed.parse()?,
            amplitude: amplitude.parse()?,
            dt: dt.parse()?,
            window: window.parse()?,
            blocks: blocks.parse()?,
        };
        if target.is_some_and(|s| !s.is_normal() || s <= 0. || init == "laminar")
            || cw.is_some_and(|x| !x.is_normal() || x <= 0.)
            || !matches!(
                backend.as_str(),
                "cpu-mg" | "cuda-mg" | "modal" | "cuda-fft"
            )
            || !matches!(init.as_str(), "laminar" | "rolls")
            || !run.n.iter().all(|x| (8..=256).contains(x))
            || !run.n[1].is_multiple_of(2)
            || !(1.0..=10000.).contains(&run.re)
            || !(0.0..=10.).contains(&run.amplitude)
            || (init == "laminar" && (run.amplitude != 0. || tile_seed))
            || !(1e-10..=1.).contains(&run.dt)
            || !(run.dt..=1000.).contains(&run.window)
            || !(1..=65536).contains(&run.blocks)
        {
            return Err("Invalid channel configuration. Use 8..256 cells per axis, even NY, positive step and window, and zero amplitude for laminar flow.".into());
        }
        if let Some(target) = filter {
            filter::factors(run.n, target)?;
        }
        Ok(run)
    }
    fn lengths(&self) -> [f64; 2] {
        if self.full_box {
            [4. * TAU, 1.5 * TAU]
        } else {
            [2. * TAU, TAU]
        }
    }
    fn grid(&self) -> Result<GridGeometry> {
        let [nx, ny, nz] = self.n.map(|x| x as f64);
        let h = 2. / ny;
        let [lx, lz] = self.lengths();
        Ok(GridGeometry::new(
            self.n.map(|n| n as u64),
            [lx / nx, h, lz / nz],
            [0.; 3],
        )?)
    }
    fn simulation(&self, grid: GridGeometry) -> Result<ForcedCutSimulation> {
        let props = MaterialProperties::new(1., 1. / self.re)?;
        let backend = match self.backend.as_str() {
            "cpu-mg" => PressureBackend::Multigrid,
            "modal" => PressureBackend::Cpu,
            _ => PressureBackend::CudaMultigrid,
        };
        let mut walls = NoSlipWalls::default();
        walls.0[1] = [true; 2];
        let inner = VoxelMaterialSimulation::new_with_pressure_backend(
            grid.clone(),
            MaterialPair::new(props, props),
            &vec![0.; grid.cell_len()],
            VoxelMaterialConfig {
                gravity: if self.target.is_some() {
                    [0.; 3]
                } else {
                    [1., 0., 0.]
                },
                memory_limit: LIMIT,
                pressure: PressureSettings {
                    relative_residual: 1e-9,
                    absolute_residual: 1e-12,
                    divergence_limit: 1e-7,
                    max_iterations: 2000,
                },
            },
            VoxelMaterialPhysics {
                periodic_axes: [true, false, true],
                no_slip_walls: walls,
                momentum_transport: MomentumTransport::Centered,
                ..Default::default()
            },
            backend,
        )?;
        let mut flow = ForcedCutSimulation::new_channel(inner)?;
        if self.backend == "modal" {
            flow.enable_channel_modes()?;
        }
        if let Some(cw) = self.cw {
            flow.enable_channel_wale(cw)?;
        }
        if backend.is_cuda() {
            flow.enable_cuda_viscosity(LIMIT)?;
        }
        Ok(flow)
    }
    fn initial_field(&self, grid: &GridGeometry) -> impl Fn(Axis, [usize; 3]) -> f64 + use<> {
        let re = self.re;
        let ny = self.n[1] as f64;
        let h = 2. / ny;
        let laminar = self.init == "laminar";
        let sample = seed::waves(
            grid,
            re,
            self.amplitude,
            self.seed,
            self.tile_seed.then_some(self.full_box),
        );
        let factor = if let Some(target) = self.target {
            let mean = seed::waves(grid, re, 0., self.seed, None);
            target * ny
                / (0..self.n[1])
                    .map(|j| mean(Axis::X, [0, j, 0]))
                    .sum::<f64>()
        } else {
            1.
        };
        move |a, p| {
            if !laminar {
                return factor * sample(a, p);
            }
            let y = (p[1] as f64 + 0.5) * h;
            if a == Axis::X {
                0.5 * re * (y * (2. - y) + 0.25 * h * h)
            } else {
                0.
            }
        }
    }
    fn run(&self, out: &mut impl Write) -> Result<()> {
        let mut flow = self.solver()?;
        let [lx, lz] = self.lengths();
        let volume = 2. * lx * lz;
        let mut previous = flow.snapshot(volume)?;
        let mut boxes = self
            .filter
            .map(|target| filter::Sampler::new(&mut flow, self.n, target))
            .transpose()?;
        let extra = if self.cw.is_some() {
            ",cw,nu_t_mean,nu_t_peak"
        } else {
            ""
        };
        let drive = if self.target.is_some() {
            ",bulk_target_m_s,drive_pa_m"
        } else {
            ""
        };
        let dims = if self.full_box { ",lx_m,lz_m" } else { "" };
        let tile = if self.tile_seed { ",tile_seed" } else { "" };
        let layers = if self.backend == "cuda-fft" {
            statistics::LAYER_HEADER
        } else {
            ""
        };
        let filtered = if boxes.is_some() { filter::HEADER } else { "" };
        writeln!(out, "{HEADER}{extra}{drive}{dims}{tile}{layers}{filtered}")?;
        let [nx, ny, nz] = self.n;
        let metadata = format!(
            "{},{nx},{ny},{nz},{},{},{},{},{},{},{}",
            self.backend,
            self.re,
            self.init,
            self.seed,
            self.amplitude,
            self.dt,
            self.window,
            self.blocks
        );
        for block in 1..=self.blocks {
            let start = flow.time();
            let end = self.window * block as f64;
            let (bulk, kinetic) = (previous.bulk, previous.kinetic);
            let mut w = Window::new(ny, volume);
            while flow.time() < end {
                let remain = end - flow.time();
                let request = if remain <= self.dt + 32. * f64::EPSILON * end {
                    remain
                } else {
                    self.dt
                };
                let dt = flow.advance(self, request, &mut previous, &mut w)?;
                if let Some(b) = &mut boxes {
                    b.sample(&mut flow, dt)?;
                }
            }
            let (nu_mean, nu_peak) = (w.nu_mean, w.nu_peak);
            let tile = if self.tile_seed { ",1" } else { "" };
            let prefix = format!(
                "{metadata},{block},{start},{end},{},{},{},{},{},{},{},{},{bulk},{},{},{},{kinetic},{},{},{},{},{},{}",
                w.steps,
                w.retries,
                w.dt_min,
                w.dt_max,
                w.iterations,
                w.max_div,
                w.max_courant,
                w.max_impulse_defect,
                previous.bulk,
                w.wall[0] / w.elapsed,
                w.wall[1] / w.elapsed,
                previous.kinetic,
                w.gravity,
                w.dissipation,
                w.explicit,
                w.advection,
                w.projection
            );
            let extra = self.cw.map_or_else(String::new, |cw| {
                format!(",{cw},{},{nu_peak}", nu_mean / w.elapsed)
            });
            let drive = self.target.map_or_else(String::new, |target| {
                format!(",{target},{}", w.drive_impulse / (volume * w.elapsed))
            });
            let dims = if self.full_box {
                format!(",{lx},{lz}")
            } else {
                String::new()
            };
            for (j, moments) in w.moments.iter().enumerate() {
                let y = (2 * j + 1) as f64 / ny as f64;
                let [u, v, z, uu, vv, ww, uv] = moments.map(|x| x / w.elapsed);
                let layer = w.layer(j);
                let filtered = boxes
                    .as_ref()
                    .map_or_else(String::new, |b| b.row(j, w.elapsed));
                writeln!(
                    out,
                    "{prefix},{j},{y},{u},{v},{z},{uu},{vv},{ww},{uv}{extra}{drive}{dims}{tile}{layer}{filtered}"
                )?;
            }
            if let Some(b) = &mut boxes {
                b.clear();
            }
            out.flush()?;
        }
        Ok(())
    }
}
fn main() -> Result<()> {
    Run::parse(&std::env::args().skip(1).collect::<Vec<_>>())?
        .run(&mut std::io::BufWriter::new(std::io::stdout().lock()))
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn parse(args: &str) -> Result<Run> {
        Run::parse(
            &args
                .split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn changing_stress_bound_reaches_the_physical_block_end() {
        // The old retries exhausted all eight trials on this short run.
        let run = parse("modal 8 8 8 182.088 rolls 5 9 .02 .08 1 --wale=0.6").unwrap();
        let mut csv = Vec::new();
        run.run(&mut csv).unwrap();
        let csv = String::from_utf8(csv).unwrap();
        let mut lines = csv.lines();
        let fields = lines.next().unwrap().split(',').collect::<Vec<_>>();
        let rows = lines.collect::<Vec<_>>();
        assert_eq!(rows.len(), 8);
        let field = |name| {
            let i = fields.iter().position(|v| *v == name).unwrap();
            rows[0].split(',').nth(i).unwrap().parse::<f64>().unwrap()
        };
        assert_eq!(field("end_s"), run.window);
        assert!(field("retries") > 0.);
        assert!(field("nu_t_peak") > 0.);
        assert!(field("divergence_s_inv") <= 1e-7);
    }

    #[test]
    fn options_are_unique_and_physical() {
        let args = "cpu-mg 8 8 8 182.088 rolls 5 1 .01 .1 2";
        let valid = parse(&format!("{args} --bulk=15 --full-box --wale=0.25")).unwrap();
        assert_eq!(valid.lengths(), [4. * TAU, 1.5 * TAU]);
        assert_eq!(valid.target, Some(15.));
        assert_eq!(valid.cw, Some(0.25));
        for option in [
            "--wale=0",
            "--wale=inf",
            "--wale=-1",
            "--wale=0.2 --wale=0.5",
            "--bulk=nan",
            "--bulk=0",
            "--bulk=2 --bulk=3",
            "--full-box --full-box",
            "--other",
        ] {
            assert!(parse(&format!("{args} {option}")).is_err());
        }
        assert!(parse("modal 8 8 8 10 laminar 1 0 .001 .05 2 --bulk=4").is_err());
        assert!(parse("modal 8 9 8 10 laminar 1 0 .001 .05 2").is_err());
    }
}
