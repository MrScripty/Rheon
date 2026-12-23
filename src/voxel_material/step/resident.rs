//! Device-resident specialization of the uniform plane channel.
//! Only the layer statistics return to the host during ordinary stepping.
mod audit;
use super::{MAX_STEP_ATTEMPTS, retry_timestep, stress_retry_ratio};
use crate::{
    GridGeometry,
    voxel_material::{VoxelMaterialError as Error, sum},
};
use rheon_cuda::{ChannelDevice, ChannelRows};

use crate::voxel_material::ChannelForcing;

/// XZ plane averages. Fluxes refer to the interval ending at the sampled
/// velocity. They vanish before the first accepted step.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ChannelPlane {
    /// End-state centre samples of u, v, w, uu, vv, ww and uv in SI.
    pub moments: [f64; 7],
    /// Molecular shear on the low Y interface, positive for increasing u.
    pub molecular_pa: f64,
    /// Effective shear minus its molecular part at that interface.
    pub modeled_pa: f64,
    /// RK-weighted negative Y flux of streamwise momentum on that interface.
    pub advective_pa: f64,
    /// Mean change in X speed (m/s) due to periodic pressure correction.
    pub pressure_delta: f64,
}

impl ChannelPlane {
    /// X momentum transported towards decreasing Y per area and time.
    pub fn total_pa(self) -> f64 {
        self.molecular_pa + self.modeled_pa + self.advective_pa
    }
}

/// Statistics of one accepted interval. Energies are for the whole box.
#[derive(Clone, Copy, Debug)]
pub struct ResidentStep {
    pub dt: f64,
    pub attempts: usize,
    /// Positive drag is in the streamwise direction at both walls.
    pub wall_pa: [f64; 2],
    pub bulk: f64,
    pub kinetic_j: f64,
    pub dissipation_j: f64,
    pub explicit_j: f64,
    pub advection_loss_j: f64,
    pub projection_loss_j: f64,
    pub drive_impulse_ns: f64,
    pub drive_work_j: f64,
    pub nu_t_mean: f64,
    pub nu_t_peak: f64,
    pub max_divergence: f64,
    pub pressure_residual_l2: f64,
    pub rhs_l2: f64,
    pub courant: f64,
    /// Largest mismatch in a single layer's X velocity change (m/s).
    pub max_layer_defect: f64,
    pub impulse_defect_ns: f64,
    pub work_defect_j: f64,
}

/// Experimental unit-density, single-phase MAC solver with periodic X/Z and
/// stationary no-slip Y walls. Uses centred SSPRK3 transport, explicit stress,
/// and a double-precision FFT pressure solve with a reflected wall axis.
/// The accepted fields stay on device 0. Use [Self::read] for snapshots.
pub struct ResidentChannel {
    grid: GridGeometry,
    device: ChannelDevice,
    nu: f64,
    cw: f64,
    time: f64,
    generation: u64,
    state: State,
    trial: State,
    scratch: Vec<ChannelRows>,
}

struct State {
    planes: Vec<ChannelPlane>,
    kinetic: f64,
    bulk: f64,
    rate: f64,
    divergence: f64,
}

fn failure(e: rheon_cuda::Error) -> Error {
    match e {
        rheon_cuda::Error::InvalidInput => Error::InvalidSettings,
        _ => Error::CudaTransportFailure(e.to_string()),
    }
}

impl ResidentChannel {
    /// Use positive molecular kinematic viscosity in m²/s. Supply a positive
    /// Cw for WALE or None for molecular stress alone. The input contains
    /// X, Y and Z arrays of N lower face speeds, X fastest. Both Y walls
    /// share the zero at j=0. The byte limit covers managed device arrays,
    /// including the FFT work area. Vendor context memory is separate.
    pub fn new(
        grid: GridGeometry,
        nu: f64,
        cw: Option<f64>,
        velocity: &[f64],
        device_limit: usize,
    ) -> Result<Self, Error> {
        if !nu.is_normal() || nu <= 0. || cw.is_some_and(|v| !v.is_normal() || v <= 0.) {
            return Err(Error::InvalidSettings);
        }
        let counts = grid.counts();
        if counts.iter().any(|n| !(4..=256).contains(n)) {
            return Err(Error::UnsupportedCounts);
        }
        if velocity.len() != 3 * grid.cell_len() {
            return Err(Error::LengthMismatch);
        }
        let mut scratch = vec![[0.; 28]; counts[1]];
        let device =
            ChannelDevice::new(counts, grid.spacing(), velocity, device_limit, &mut scratch)
                .map_err(failure)?;
        let state = || State {
            planes: vec![ChannelPlane::default(); counts[1]],
            bulk: 0.,
            kinetic: 0.,
            rate: 0.,
            divergence: 0.,
        };
        let mut initial = state();
        initial.measure(&grid, &scratch)?;
        Ok(Self {
            grid,
            device,
            nu,
            cw: cw.unwrap_or(0.),
            time: 0.,
            generation: 0,
            state: initial,
            trial: state(),
            scratch,
        })
    }

    pub fn geometry(&self) -> &GridGeometry {
        &self.grid
    }
    pub fn planes(&self) -> &[ChannelPlane] {
        &self.state.planes
    }
    /// Measure the accepted velocity at a coarser spatial resolution.
    ///
    /// Each positive factor must divide its grid count. Form disjoint boxes
    /// from the low corner of the domain. Average the cell-centred velocity
    /// in each box, then form u, v, w, uu, vv, ww, uv and average across XZ.
    /// Supply one output row per coarse Y plane. This diagnostic leaves the
    /// accepted flow, clock and momentum fluxes unchanged.
    pub fn filtered_moments(
        &mut self,
        factors: [usize; 3],
        rows: &mut [[f64; 7]],
    ) -> Result<(), Error> {
        self.device
            .filtered_moments(factors, rows)
            .map_err(failure)?;
        if rows.iter().flatten().any(|v| !v.is_finite()) {
            return Err(Error::ArithmeticFailure);
        }
        Ok(())
    }
    pub fn time(&self) -> f64 {
        self.time
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn device_bytes(&self) -> usize {
        self.device.device_bytes()
    }
    pub fn bulk(&self) -> f64 {
        self.state.bulk
    }
    pub fn kinetic_j(&self) -> f64 {
        self.state.kinetic
    }

    /// Download the accepted packed velocity (3N) and pressure (N) in Pa.
    /// Pressure uses cell 0 as the gauge and is zero before stepping.
    pub fn read(&mut self, velocity: &mut [f64], pressure: &mut [f64]) -> Result<(), Error> {
        if velocity.len() != 3 * self.grid.cell_len() || pressure.len() != self.grid.cell_len() {
            return Err(Error::LengthMismatch);
        }
        self.device.read(velocity, pressure).map_err(failure)
    }

    /// Only successful attempts publish fields, statistics and time.
    /// A stability retry may shorten dt. Cancellation is checked between
    /// synchronous GPU phases and immediately before commit.
    pub fn step(
        &mut self,
        requested_dt: f64,
        drive: ChannelForcing,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<ResidentStep, Error> {
        if !requested_dt.is_normal() || requested_dt <= 0. {
            return Err(Error::InvalidTimeStep);
        }
        let (ChannelForcing::Acceleration(value) | ChannelForcing::BulkSpeed(value)) = drive;
        if !value.is_finite() {
            return Err(Error::InvalidSettings);
        }
        let mut dt = requested_dt;
        if self.state.rate > 0.475 / dt {
            dt = (0.475 / self.state.rate).next_down();
        }
        let generation = self
            .generation
            .checked_add(1)
            .ok_or(Error::CapacityOverflow)?;
        for attempt in 1..=MAX_STEP_ATTEMPTS {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            let end = self.time + dt;
            if !dt.is_normal() || !end.is_finite() || end <= self.time {
                return Err(Error::InvalidTimeStep);
            }
            let [total, bound] = self.device.predict(dt, self.nu, self.cw).map_err(failure)?;
            let number = bound * dt;
            if !number.is_finite() || number < 0. {
                return Err(Error::ArithmeticFailure);
            }
            if number > 1. {
                if attempt == MAX_STEP_ATTEMPTS {
                    return Err(Error::ViscousStability { number });
                }
                dt = retry_timestep(
                    dt,
                    stress_retry_ratio(number, attempt, self.cw > 0.),
                    attempt,
                )?;
                continue;
            }
            if cancelled() {
                return Err(Error::Cancelled);
            }
            let initial = total / self.grid.cell_len() as f64;
            let (change, remainder, midpoint) = match drive {
                ChannelForcing::Acceleration(a) => (a * dt, 0., initial + 0.5 * a * dt),
                ChannelForcing::BulkSpeed(target) => super::forced::channel_change(initial, target),
            };
            self.device
                .project(change, remainder, &mut self.scratch)
                .map_err(failure)?;
            self.trial.measure(&self.grid, &self.scratch)?;
            let courant = self.state.rate.max(self.trial.rate) * dt;
            if courant > 0.5 {
                if attempt == MAX_STEP_ATTEMPTS {
                    return Err(Error::Courant {
                        actual: courant,
                        limit: 0.5,
                    });
                }
                dt = retry_timestep(dt, 0.5 / courant, attempt)?;
                continue;
            }
            let report = self.audit(audit::Interval {
                dt,
                attempt,
                change,
                midpoint,
                drive,
                courant,
            })?;
            if cancelled() {
                return Err(Error::Cancelled);
            }
            self.device.commit().map_err(failure)?;
            std::mem::swap(&mut self.state, &mut self.trial);
            self.time = end;
            self.generation = generation;
            return Ok(report);
        }
        Err(Error::ArithmeticFailure)
    }
}
