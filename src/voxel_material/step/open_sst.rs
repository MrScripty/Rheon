//! Experimental incompressible mean flow with transported k and omega.
//! Own the simulation to keep unsupported operations (e.g. nesting a
//! second grid without turbulence flux exchange) out of this API.
use super::{
    MomentumTransport, VoxelMaterialError as Error, VoxelMaterialSimulation as Simulation,
    VoxelMaterialStage as Stage, VoxelMaterialState as State, VoxelMaterialStepReport as Step,
};
use crate::Axis;
use crate::voxel_material::{
    ChannelEddyViscosity, ChannelSstReport, SstBoundaries, SstInflow, SstProduction,
};

/// Single-fluid SST-2003m on a uniform rectangular grid with openings.
/// Pressure includes the isotropic turbulent stress 2ρk/3. Set the
/// pressure reservoirs accordingly. The model assumes a turbulent
/// mean flow and smooth stationary walls. It does not predict transition.
pub struct OpenSstSimulation {
    pub(super) inner: Simulation,
}

impl OpenSstSimulation {
    /// Take a fresh simulation with positive molecular viscosity, a
    /// pressure opening and at least one no-slip wall. Stationary solid
    /// boxes and full-cell masks are supported. Wet cells and all inflow
    /// must have the same pure material. Dry field entries are ignored.
    /// Supply nonnegative k (m²/s²) and positive ω (1/s) in X-fastest
    /// cell order, and one reservoir per opening including pressure faces.
    /// A configured velocity ramp is retained. No thermal coupling,
    /// incremental pressure or intergrid exchange is supported.
    /// Use [SstProduction::StrainWork] for consistency with the mean stress.
    pub fn new(
        mut sim: Simulation,
        k: &[f64],
        omega: &[f64],
        boundaries: SstBoundaries,
        production: SstProduction,
    ) -> Result<Self, Error> {
        let state = sim.state();
        if state.generation() != 0
            || !state.open.has_pressure()
            || state.cut_cell_geometry().is_some()
            || sim.open_phase().is_none()
            || state.developed_axis.is_some()
            || sim.thermal.is_some()
            || sim.capillarity.is_some()
            || sim.transport.diffusion.is_some()
            || sim.momentum_transport() == MomentumTransport::Incremental
        {
            return Err(Error::InvalidSettings);
        }
        sim.allocated_bytes = sim.viscosity.enable_sst(
            &sim.state,
            [k, omega],
            boundaries,
            production,
            sim.allocated_bytes,
            sim.config.memory_limit,
        )?;
        Ok(Self { inner: sim })
    }

    /// Override the uniform k and ω reservoir on a velocity or pressure
    /// opening. Supply one value per material panel, indexed by its normal
    /// MAC face (0 or N along `axis`, cell indices in the other directions).
    /// k must be nonnegative in m²/s² and ω positive in s⁻¹.
    ///
    /// Only incoming advection uses this profile, including local backflow.
    /// Outgoing flux uses the adjacent interior state. Diffusive flux at
    /// openings remains zero. The velocity and initial scalars are unchanged.
    /// Call once per opening before stepping. The callback is sampled during
    /// setup, and an error leaves the previous reservoir in effect.
    pub fn set_inflow_profile(
        &mut self,
        axis: Axis,
        high: bool,
        sample: impl FnMut([usize; 3]) -> SstInflow,
    ) -> Result<(), Error> {
        let sim = &mut self.inner;
        sim.allocated_bytes = sim.viscosity.set_sst_inflow(
            &sim.state,
            axis,
            usize::from(high),
            sample,
            sim.allocated_bytes,
            sim.config.memory_limit,
        )?;
        Ok(())
    }

    /// Replace the CPU pressure workspace before stepping with a direct
    /// separable inverse. Setup must accommodate both workspaces.
    pub fn enable_pressure_modes(&mut self) -> Result<(), Error> {
        let sim = &mut self.inner;
        if sim.state.generation() != 0 {
            return Err(Error::InvalidSettings);
        }
        sim.allocated_bytes = sim.projection.use_open_modes(
            &sim.state,
            sim.allocated_bytes,
            sim.config.memory_limit,
        )?;
        Ok(())
    }

    /// Continue transverse shear through both ends of a straight
    /// X-directed channel with a velocity inlet, pressure outlet,
    /// stationary Y walls and periodic Z. Use only when transverse
    /// speeds have negligible axial gradients at both sections.
    /// Reservoir openings retain zero applied shear by default.
    /// Call before advancing. Embedded objects are unsupported.
    pub fn enable_developed_end_shear(&mut self) -> Result<(), Error> {
        self.inner.viscosity.enable_end_shear(&self.inner.state)
    }

    /// Accelerate bulk momentum stress on CUDA. Scalar transport and
    /// the exterior wall stresses stay on the host.
    pub fn enable_cuda_viscosity(&mut self, device_limit: usize) -> Result<(), Error> {
        self.inner.allocate_cuda_viscosity(device_limit)
    }

    pub fn state(&self) -> &State {
        self.inner.state()
    }

    /// Replace the projected startup field with a compatible flow in m/s
    /// before stepping. The callback receives MAC face indices. Prescribed
    /// speeds and impermeable planes must match exactly. The solver copies
    /// the periodic seams and checks the same divergence limit as a step.
    pub fn initialize_velocity(
        &mut self,
        velocity: impl FnMut(Axis, [usize; 3]) -> f64,
    ) -> Result<(), Error> {
        self.sample_initial(None, velocity)?;
        let sim = &mut self.inner;
        std::mem::swap(&mut sim.state.velocity, &mut sim.candidate.velocity);
        Ok(())
    }

    /// Set a compatible initial field and hold its signed normal speeds on
    /// one velocity inlet. This replaces the configured uniform speed.
    /// Flow must be inward or zero locally with positive total inflow.
    /// Call once before stepping, without a ramp.
    ///
    /// `velocity` samples the whole MAC field as in [Self::initialize_velocity].
    /// `tangent` gives incoming advective speeds in m/s for the other two
    /// staggered components on that plane. Its normal index is 0 or N.
    /// Periodic seams are copied. A component normal to an intersecting
    /// wall must vanish there. Tangential viscous traction defaults to
    /// zero. See [Self::enable_developed_end_shear] for a straight duct.
    /// Neither callback is retained. Errors leave the accepted field
    /// and the original inlet intact.
    pub fn initialize_profiled_inlet(
        &mut self,
        axis: Axis,
        high: bool,
        velocity: impl FnMut(Axis, [usize; 3]) -> f64,
        tangent: impl FnMut(Axis, [usize; 3]) -> f64,
    ) -> Result<(), Error> {
        let side = usize::from(high);
        let sim = &self.inner;
        if sim.inlet_ramp.is_some()
            || sim.state.inlet.is_some()
            || sim.state.open.0[axis.index()][side]
                .and_then(|f| f.prescribed_speed(side))
                .is_none()
        {
            return Err(Error::InvalidSettings);
        }
        self.sample_initial(Some((axis, side)), velocity)?;
        let sim = &mut self.inner;
        let profile = std::sync::Arc::new(crate::voxel_material::inlet::Profile::new(
            &sim.candidate,
            axis,
            side,
            tangent,
            sim.allocated_bytes,
            sim.config.memory_limit,
        )?);
        sim.allocated_bytes += profile.bytes;
        sim.candidate.inlet = Some(profile.clone());
        sim.state.inlet = Some(profile);
        std::mem::swap(&mut sim.state.velocity, &mut sim.candidate.velocity);
        Ok(())
    }

    fn sample_initial(
        &mut self,
        replace: Option<(Axis, usize)>,
        mut velocity: impl FnMut(Axis, [usize; 3]) -> f64,
    ) -> Result<(), Error> {
        let sim = &mut self.inner;
        if sim.state.generation() != 0 {
            return Err(Error::InvalidSettings);
        }
        let n = sim.state.geometry().counts();
        let periodic = sim.state.periodic_axes();
        let state = &sim.state;
        super::refinement::sample_faces(
            &mut sim.candidate,
            |axis, p| {
                let d = axis.index();
                let speed = super::checked(velocity(axis, p))?;
                if state
                    .solid()
                    .is_some_and(|solid| solid.blocks_face(axis, p))
                {
                    return if speed == 0. {
                        Ok(0.)
                    } else {
                        Err(Error::InvalidSettings)
                    };
                }
                if !periodic[d]
                    && let Some(side) = crate::voxel_material::boundary::face_side(p[d], n[d])
                    && replace != Some((axis, side))
                {
                    let required = match state.open.0[d][side] {
                        Some(_) => state.prescribed_normal(axis, side, p),
                        None => Some(0.),
                    };
                    if required.is_some_and(|value| speed != value) {
                        return Err(Error::InvalidSettings);
                    }
                }
                Ok(speed)
            },
            sim.config.pressure.divergence_limit,
        )
    }

    /// Distance in metres from a wet cell centre to the closest no-slip
    /// wall, including periodic images. Dry or out-of-grid cells return None.
    pub fn wall_distance_m(&self, p: [usize; 3]) -> Option<f64> {
        self.inner.viscosity.sst_wall_distance(self.state(), p)
    }

    /// Current accepted k and ω, including the supplied initial fields.
    /// Both fields are zero in dry cells, which have no scalar inventory.
    pub fn fields(&self) -> (&[f64], &[f64]) {
        self.inner
            .viscosity
            .channel_sst()
            .expect("SST enabled at construction")
    }

    /// Accepted scalar balance, including backflow, and strain work.
    pub fn report(&self) -> Option<ChannelSstReport> {
        self.inner.viscosity.channel_sst_report()
    }

    pub fn eddy_viscosity(&self) -> Option<ChannelEddyViscosity> {
        self.inner.viscosity.channel_eddy_viscosity()
    }

    pub fn allocated_bytes(&self) -> usize {
        self.inner.allocated_bytes()
    }

    pub fn last_report(&self) -> Option<Step> {
        self.inner.last_report()
    }

    /// Also integrate [the opening momentum balance](Simulation::step_with_open_momentum).
    /// Normal stresses use the local effective viscosity. Tangential
    /// wall stresses, including constrained samples, are molecular.
    pub fn step_with_open_momentum(
        &mut self,
        requested_dt: f64,
        cancelled: impl FnMut(Stage) -> bool,
    ) -> Result<(Step, super::OpenMomentum), Error> {
        self.inner.step_with_open_momentum(requested_dt, cancelled)
    }

    /// Advance all fields together. Stability limits may shorten the
    /// interval. A failed or cancelled trial leaves all accepted data intact.
    pub fn step(
        &mut self,
        requested_dt: f64,
        cancelled: impl FnMut(Stage) -> bool,
    ) -> Result<Step, Error> {
        self.inner.step(requested_dt, cancelled)
    }
}
