//! Face-resolved forcing for the single-grid material integrator.
mod channel;
use super::{
    MomentumTransport, VoxelMaterialError as Error, VoxelMaterialSimulation as Simulation,
    VoxelMaterialStage as Stage, VoxelMaterialState as State, VoxelMaterialStepReport as Step,
    face_mass,
};
use crate::voxel_material::{ChannelEddyViscosity, acceleration};
pub(super) use channel::ChannelDrive;
#[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
pub(super) use channel::channel_change;

/// A material timestep with additional prescribed acceleration. Energy
/// and impulse cover only this source. Gravity is already in the predictor.
#[derive(Debug, Clone, Copy)]
pub struct ForcedCutReport {
    pub step: Step,
    /// Impulse on free fluid velocities, world XYZ in N·s.
    pub impulse_ns: [f64; 3],
    /// Impulse times the mean of the two speeds bracketing the source, J.
    pub work_j: f64,
}

/// A stationary cut domain, periodic channel or sealed tank with spatially varying forcing.
/// Uses the ordinary material transport, viscosity, pressure, loads and
/// commit checks. This mode owns the simulation because the standard
/// recording format does not describe a history of applied fields.
pub struct ForcedCutSimulation {
    inner: Simulation,
    eddy: Option<ChannelEddyViscosity>,
}

/// Sealed isothermal tank with bounded geometric volume-of-fluid transport.
/// The optional floor block occupies whole cells. Acceleration fields act on
/// mixture mass and do not impose an impermeable moving boundary. This owner
/// keeps both the transport choice and external forcing out of donor replays.
pub struct GeometricTank(ForcedCutSimulation);

impl GeometricTank {
    /// Adopt a fresh, nonperiodic tank with host phase and donor momentum,
    /// no capillarity or species diffusion, and at most a fixed floor block.
    pub fn new(sim: Simulation) -> Result<Self, Error> {
        if sim.state.periodic_axes().contains(&true)
            || (sim.state.solid().is_some() && sim.state.floor_block_bounds().is_none())
            || sim.uses_cuda_momentum()
            || sim.momentum_transport() != MomentumTransport::DonorCell
        {
            return Err(Error::InvalidSettings);
        }
        let mut tank = ForcedCutSimulation::from_stationary(sim)?;
        tank.inner.transport.phase_scheme = crate::voxel_material::transport::PhaseScheme::Plic;
        tank.inner.projection.geometric_tank = true;
        Ok(Self(tank))
    }

    pub fn state(&self) -> &State {
        self.0.state()
    }

    pub fn pressure_backend(&self) -> crate::voxel_material::PressureBackend {
        self.0.inner.pressure_backend()
    }

    /// Advance without external forcing, with the same timestep retries as
    /// [Simulation::step]. Configured gravity remains active.
    pub fn step(&mut self, dt: f64, cancelled: impl FnMut(Stage) -> bool) -> Result<Step, Error> {
        self.0.inner.step(dt, cancelled)
    }

    /// Advance with a prescribed field for exactly this interval. As in
    /// [ForcedCutSimulation::step], the caller handles stability retries.
    pub fn step_forced(
        &mut self,
        dt: f64,
        acceleration: [&[f64]; 3],
        cancelled: impl FnMut(Stage) -> bool,
    ) -> Result<ForcedCutReport, Error> {
        self.0.step(dt, acceleration, cancelled)
    }
}

impl ForcedCutSimulation {
    /// Adopt a fresh sealed, uncut tank with arbitrary liquid fractions.
    /// The face accelerations act on the advected mixture mass. This
    /// source displaces no fluid and does not impose an impermeable body.
    pub fn new_tank(sim: Simulation) -> Result<Self, Error> {
        if sim.state.solid().is_some() || sim.state.periodic_axes().contains(&true) {
            return Err(Error::InvalidSettings);
        }
        Self::from_stationary(sim)
    }

    /// Take a fresh sealed nonperiodic single-fluid cut simulation.
    /// No thermal coupling, diffusion of species, incremental pressure,
    /// wall strips or pressure response probes. Unsupported combinations
    /// return [Error::InvalidSettings].
    pub fn new(sim: Simulation) -> Result<Self, Error> {
        if sim.state.pressure_work_density().is_err() || sim.state.periodic_axes().contains(&true) {
            return Err(Error::InvalidSettings);
        }
        Self::from_stationary(sim)
    }

    /// Take a fresh single-fluid channel with no solid. Both tangential
    /// directions must be periodic and the two end walls must be no-slip.
    /// The thermal, transport and pressure restrictions of [Self::new] apply.
    pub fn new_channel(sim: Simulation) -> Result<Self, Error> {
        let state = sim.state();
        let periodic = state.periodic_axes();
        let phase = state.liquid_fraction()[0];
        if state.solid().is_some()
            || periodic.iter().filter(|&&p| p).count() != 2
            || state.no_slip_walls().0 != periodic.map(|p| [!p; 2])
            || (phase != 0. && phase != 1.)
            || state.liquid_fraction().iter().any(|&f| f != phase)
        {
            return Err(Error::InvalidSettings);
        }
        Self::from_stationary(sim)
    }

    fn from_stationary(sim: Simulation) -> Result<Self, Error> {
        if sim.state.generation() != 0
            || !sim.state.open.is_empty()
            || sim.state.solid_frame().is_some()
            || sim.state.refinement_axes().contains(&true)
            || sim.state.developed_axis.is_some()
            || sim.thermal.is_some()
            || sim.capillarity.is_some()
            || sim.transport.diffusion.is_some()
            || sim.momentum_transport() == MomentumTransport::Incremental
            || sim.strips.is_some()
            || sim.response.is_some()
        {
            return Err(Error::InvalidSettings);
        }
        Ok(Self {
            inner: sim,
            eddy: None,
        })
    }

    /// Before the first interval, select the experimental two-average
    /// quadratic slope at every no-slip outer wall. Requires cubic cells,
    /// two full fluid layers at each such wall and at least one wall.
    /// Embedded solids keep their original stress rule.
    pub fn enable_quadratic_outer_walls(&mut self) -> Result<(), Error> {
        self.inner
            .viscosity
            .enable_quadratic_outer_walls(&self.inner.state)
    }

    /// Select planar embedded shear from wet aperture averages on a
    /// fresh cut domain. The same near-wall visibility and phase tests as
    /// [Simulation::enable_planar_wall_traction] determine eligibility.
    /// Other patches retain their full-cell sample. Exterior walls are
    /// independent. Both trial states retain this option across retries.
    pub fn enable_averaged_wall_traction(&mut self) -> Result<(), Error> {
        self.inner.enable_averaged_wall_traction()
    }

    /// Enable GPU bulk strain on a channel or cut domain, using the same
    /// pressure and viscosity device budget as the ordinary cut solver.
    /// The host evaluates boundary stresses and checks the combined work.
    pub fn enable_cuda_viscosity(&mut self, device_limit: usize) -> Result<(), Error> {
        self.inner.allocate_cuda_viscosity(device_limit)
    }

    pub fn uses_cuda_viscosity(&self) -> bool {
        self.inner.uses_cuda_viscosity()
    }

    pub fn state(&self) -> &State {
        self.inner.state()
    }
    pub fn last_report(&self) -> Option<Step> {
        self.inner.last_report()
    }

    /// Replace the CPU pressure workspace of a fresh [Self::new_channel]
    /// with a direct solve in periodic and wall-normal modes. Requires
    /// enough room for both workspaces during setup. The residual and
    /// corrected divergence limits remain those of the original solver.
    pub fn enable_channel_modes(&mut self) -> Result<(), Error> {
        if self.state().generation() != 0 || !self.state().periodic_axes().contains(&true) {
            return Err(Error::InvalidSettings);
        }
        let sim = &mut self.inner;
        sim.allocated_bytes = sim.projection.use_channel_modes(
            &sim.state,
            sim.allocated_bytes,
            sim.config.memory_limit,
        )?;
        Ok(())
    }

    /// Enable experimental wall-adapting local eddy viscosity (WALE)
    /// on a fresh [Self::new_channel] simulation. Supply a positive
    /// dimensionless Cw. Uses the cube root of cell volume as the filter
    /// width and adds one f64 per cell to the host memory budget.
    /// The wall itself retains molecular viscosity. CPU and CUDA bulk
    /// stresses use the same host-computed cell field.
    pub fn enable_channel_wale(&mut self, cw: f64) -> Result<(), Error> {
        if self.state().generation() != 0 || !self.state().periodic_axes().contains(&true) {
            return Err(Error::InvalidSettings);
        }
        let sim = &mut self.inner;
        sim.allocated_bytes =
            sim.viscosity
                .enable_channel_wale(cw, sim.allocated_bytes, sim.config.memory_limit)?;
        Ok(())
    }

    /// Enable SST-2003m on a fresh single-fluid [Self::new_channel].
    /// Supply nonnegative k in m²/s² and positive omega in 1/s in X-fastest
    /// cell order. Requires positive molecular viscosity. Exclusive with WALE.
    /// The velocity is a mean flow and pressure includes isotropic turbulent
    /// stress. This experimental mode does not model transition.
    pub fn enable_channel_sst(&mut self, k: &[f64], omega: &[f64]) -> Result<(), Error> {
        self.enable_channel_sst_with_production(
            k,
            omega,
            crate::voxel_material::SstProduction::CellGradient,
        )
    }

    /// As in [Self::enable_channel_sst], with the choice of how to sample
    /// strain for turbulence production. StrainWork uses the same rows
    /// as the bulk viscous stress, including the periodic seams.
    pub fn enable_channel_sst_with_production(
        &mut self,
        k: &[f64],
        omega: &[f64],
        production: crate::voxel_material::SstProduction,
    ) -> Result<(), Error> {
        let sim = &mut self.inner;
        if sim.state.generation() != 0 || !sim.state.periodic_axes().contains(&true) {
            return Err(Error::InvalidSettings);
        }
        sim.allocated_bytes = sim.viscosity.enable_sst(
            &sim.state,
            [k, omega],
            Default::default(),
            production,
            sim.allocated_bytes,
            sim.config.memory_limit,
        )?;
        Ok(())
    }

    /// Accepted k and omega in cell order, including the initial values.
    pub fn channel_sst(&self) -> Option<(&[f64], &[f64])> {
        self.inner.viscosity.channel_sst()
    }

    /// Scalar balances for the last accepted SST step.
    pub fn channel_sst_report(&self) -> Option<crate::voxel_material::ChannelSstReport> {
        self.inner.viscosity.channel_sst_report()
    }

    /// Eddy viscosity statistics for the most recently accepted interval, or
    /// `None` before the first step and when the model is disabled.
    pub fn channel_eddy_viscosity(&self) -> Option<ChannelEddyViscosity> {
        self.eddy
    }

    /// Set face speeds in m/s on a fresh [Self::new_channel] simulation.
    /// The callback receives the component and its MAC face indices.
    /// Return zero on both impermeable planes. Only the lower copy of
    /// periodic seams is sampled. The field must satisfy the configured
    /// divergence limit. Failure leaves the accepted velocities intact.
    pub fn initialize_channel_velocity(
        &mut self,
        mut velocity: impl FnMut(crate::Axis, [usize; 3]) -> f64,
    ) -> Result<(), Error> {
        let sim = &mut self.inner;
        let periodic = sim.state.periodic_axes();
        if sim.state.generation() != 0 || !periodic.contains(&true) {
            return Err(Error::InvalidSettings);
        }
        let n = sim.state.geometry().counts();
        super::refinement::sample_faces(
            &mut sim.candidate,
            |axis, p| {
                let d = axis.index();
                let value = super::checked(velocity(axis, p))?;
                if !periodic[d] && (p[d] == 0 || p[d] == n[d]) && value != 0. {
                    return Err(Error::InvalidSettings);
                }
                Ok(value)
            },
            sim.config.pressure.divergence_limit,
        )?;
        std::mem::swap(&mut sim.state.velocity, &mut sim.candidate.velocity);
        Ok(())
    }

    /// Advance the periodic channel with the configured constant acceleration
    /// alone. Its tangential component represents a mean pressure gradient
    /// divided by minus the density. As in [Simulation::step], stability
    /// retries can shorten the requested interval.
    pub fn step_channel(
        &mut self,
        requested_dt: f64,
        cancelled: impl FnMut(Stage) -> bool,
    ) -> Result<Step, Error> {
        if !self.state().periodic_axes().contains(&true) {
            return Err(Error::InvalidSettings);
        }
        let report = self.inner.step(requested_dt, cancelled)?;
        self.eddy = self.inner.viscosity.channel_eddy_viscosity();
        Ok(report)
    }

    /// Advance exactly `dt` seconds. Supply interval-mean accelerations in
    /// m/s² in MAC face order, zero on fixed faces and identical on both
    /// copies of periodic faces. The source acts after
    /// viscosity and gravity and before projection. A shorter interval
    /// can require a different acceleration, so a stability or Courant
    /// failure returns to the caller without shortening the step. Errors
    /// and cancellation leave the last accepted fields and clock intact.
    pub fn step(
        &mut self,
        dt: f64,
        acceleration: [&[f64]; 3],
        cancelled: impl FnMut(Stage) -> bool,
    ) -> Result<ForcedCutReport, Error> {
        self.advance(dt, acceleration, cancelled, None)
    }

    /// Advance as in [Self::step] and return the wall stress used for
    /// this interval, in [cut patch](crate::CutCellGeometry::walls) order.
    /// Each entry is tangential traction on the solid in XYZ (Pa), sampled
    /// after transport and before diffusion. Requires cut geometry. Output
    /// counts toward the memory limit and is returned only on acceptance.
    pub fn step_with_wall_shear(
        &mut self,
        dt: f64,
        acceleration: [&[f64]; 3],
        cancelled: impl FnMut(Stage) -> bool,
    ) -> Result<(ForcedCutReport, Vec<[f64; 3]>), Error> {
        let cut = self
            .state()
            .cut_cell_geometry()
            .ok_or(Error::InvalidSettings)?;
        let count = cut.walls().len();
        let check = |n: usize| {
            let total = n
                .checked_mul(size_of::<[f64; 3]>())
                .and_then(|bytes| bytes.checked_add(self.inner.allocated_bytes()))
                .ok_or(Error::CapacityOverflow)?;
            super::check_limit(total, self.inner.config.memory_limit)
        };
        check(count)?;
        let mut shear = Vec::new();
        shear
            .try_reserve_exact(count)
            .map_err(|_| Error::AllocationFailed)?;
        check(shear.capacity())?;
        shear.resize(count, [0.; 3]);
        let report = self.advance(dt, acceleration, cancelled, Some(&mut shear))?;
        Ok((report, shear))
    }

    fn advance(
        &mut self,
        dt: f64,
        acceleration: [&[f64]; 3],
        mut cancelled: impl FnMut(Stage) -> bool,
        shear: Option<&mut [[f64; 3]]>,
    ) -> Result<ForcedCutReport, Error> {
        if !dt.is_normal() || dt <= 0. {
            return Err(Error::InvalidTimeStep);
        }
        let sim = &mut self.inner;
        let mut observer = shear.map(super::TrialObserver::ForcedShear);
        let prediction = sim.predict(dt, None, &mut cancelled, observer.as_mut())?;
        let body = acceleration::apply(
            &mut sim.candidate,
            dt,
            acceleration,
            [0.; 3],
            |state, axis, i| {
                let [nx, ny, _] = state.geometry().face_counts(axis);
                let q = [i % nx, i / nx % ny, i / (nx * ny)];
                Ok((face_mass(state, state.liquid_fraction(), axis, q)?, 1.))
            },
            || cancelled(Stage::Gravity),
        )?;
        let [x, y, z] = body.impulse;
        let impulse_ns = [x.result()?, y.result()?, z.result()?];
        let work_j = body.work.result()?;
        let trial = sim.project_trial(prediction, 1, None, &mut cancelled)?;
        let step = sim.commit_trial(trial, &mut cancelled)?;
        self.eddy = sim.viscosity.channel_eddy_viscosity();
        Ok(ForcedCutReport {
            step,
            impulse_ns,
            work_j,
        })
    }
}
