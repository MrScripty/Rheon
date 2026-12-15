//! Adapt the ordinary and resident steppers to the same window clock.
use super::{Axis, ForcedCutSimulation, Result, Run, Snapshot, Window};
#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
use rheon::voxel_material::{ChannelForcing, ResidentChannel};

pub(super) enum Solver {
    Host(Box<ForcedCutSimulation>),
    #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
    Device(Box<ResidentChannel>),
}

impl Solver {
    pub fn time(&self) -> f64 {
        match self {
            Self::Host(f) => f.state().time(),
            #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
            Self::Device(f) => f.time(),
        }
    }
    pub fn snapshot(&self, volume: f64) -> Result<Snapshot> {
        match self {
            Self::Host(f) => Snapshot::read(f.state(), volume),
            #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
            Self::Device(f) => Ok(Snapshot {
                bulk: f.bulk(),
                kinetic: f.kinetic_j(),
                moments: f.planes().iter().map(|p| p.moments).collect(),
            }),
        }
    }
    pub fn advance(
        &mut self,
        run: &Run,
        request: f64,
        previous: &mut Snapshot,
        w: &mut Window,
    ) -> Result<f64> {
        match self {
            Self::Host(flow) => {
                let (step, driving) = if let Some(target) = run.target {
                    let r = flow.step_channel_at_bulk_speed(request, Axis::X, target, |_| false)?;
                    (r.step, Some((r.impulse_ns[0], r.work_j)))
                } else {
                    (flow.step_channel(request, |_| false)?, None)
                };
                if step.time <= step.interval_start {
                    return Err("Clock stalled".into());
                }
                let next = Snapshot::read(flow.state(), w.volume)?;
                w.add(previous, &next, &step, driving)?;
                if run.cw.is_some() {
                    let eddy = flow
                        .channel_eddy_viscosity()
                        .ok_or("Missing modeled viscosity")?;
                    w.nu_mean += eddy.mean_m2_s * step.dt;
                    w.nu_peak = w.nu_peak.max(eddy.max_m2_s);
                }
                *previous = next;
                Ok(step.dt)
            }
            #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
            Self::Device(flow) => {
                let drive = run
                    .target
                    .map_or(ChannelForcing::Acceleration(1.), ChannelForcing::BulkSpeed);
                let step = flow.step(request, drive, || false)?;
                w.add_device(previous, flow, &step);
                Ok(step.dt)
            }
        }
    }
}

impl Run {
    pub(super) fn solver(&self) -> Result<Solver> {
        let grid = self.grid()?;
        let velocity = self.initial_field(&grid);
        if self.backend == "cuda-fft" {
            #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
            {
                let [nx, ny, _] = grid.counts();
                let mut seed = Vec::with_capacity(grid.cell_len() * 3);
                for a in [Axis::X, Axis::Y, Axis::Z] {
                    for i in 0..grid.cell_len() {
                        seed.push(velocity(a, [i % nx, i / nx % ny, i / (nx * ny)]));
                    }
                }
                let flow = ResidentChannel::new(grid, 1. / self.re, self.cw, &seed, super::LIMIT)?;
                return Ok(Solver::Device(Box::new(flow)));
            }
            #[cfg(not(all(feature = "cuda", target_os = "linux", target_arch = "x86_64")))]
            return Err("cuda-fft requires the CUDA feature on x86-64 Linux".into());
        }
        let mut flow = self.simulation(grid)?;
        flow.initialize_channel_velocity(velocity)?;
        Ok(Solver::Host(Box::new(flow)))
    }
}
