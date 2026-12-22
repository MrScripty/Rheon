//! Advance the prescribed speed on the same accepted clock as pressure.
//! The optional transport sample moves explicit terms to the mean inlet
//! speed. The endpoint solve supplies the full physical acceleration.
use super::{
    GridGeometry, OpenBoundaries, VoxelMaterialError as Error,
    VoxelMaterialSimulation as Simulation, VoxelMaterialStage as Stage,
    VoxelMaterialState as State, check_limit, checked, divide, impose_inlets, multiply, payload,
};
use crate::Axis;
use crate::voxel_material::OpenFace;

#[derive(Clone, Copy)]
pub(super) struct InletRamp {
    duration: f64,
    target: OpenBoundaries,
    angular_frequency: Option<f64>,
}

/// Prescribed normal speed A sin(2πt/T) on a single velocity plane.
/// A is the positive configured inlet speed. The opposite pressure
/// reservoir supplies its own material when the flow reverses.
/// This owner keeps signed speeds out of constant-inlet recordings.
pub struct OscillatingInlet(Simulation);

impl OscillatingInlet {
    /// Use bounded geometric transport on the same integrated velocity
    /// history as [Self::new], including material from either reservoir
    /// during reversals. Requires an isothermal immiscible simulation
    /// with host donor momentum as in [super::GeometricTank::new].
    pub fn with_geometric_phase(sim: Simulation, period_s: f64) -> Result<Self, Error> {
        let mut run = Self::new(sim, period_s)?;
        run.0.configure_geometric_transport()?;
        Ok(run)
    }

    /// Integrated inlet history as in [Self::with_geometric_phase], with
    /// [super::GeometricTank::with_interface_substeps] to let a thin
    /// layer leave a cell in a single step, including during reversal.
    pub fn with_interface_substeps(sim: Simulation, period_s: f64) -> Result<Self, Error> {
        let mut run = Self::with_geometric_phase(sim, period_s)?;
        run.0.configure_interface_substeps()?;
        Ok(run)
    }

    /// As in [Self::new], with a compressive minmod fraction trace along
    /// the duct to reduce smearing of a reversing liquid plug. Only for
    /// isothermal immiscible flow. The pressure and inlet boundary faces
    /// and both transverse axes retain their donor fractions.
    pub fn with_limited_phase(sim: Simulation, period_s: f64) -> Result<Self, Error> {
        if sim.thermal.is_some() || sim.transport.diffusion.is_some() {
            return Err(Error::InvalidSettings);
        }
        let mut run = Self::new(sim, period_s)?;
        let axis = Axis::ALL
            .into_iter()
            .find(|a| run.0.state.open.0[a.index()][0].is_some())
            .ok_or(Error::InvalidSettings)?;
        run.0.transport.phase_scheme = crate::voxel_material::transport::PhaseScheme::Limited(axis);
        Ok(run)
    }

    /// Take a fresh straight duct with a single velocity inlet and a
    /// pressure outlet on the other end. Transport uses the analytic
    /// mean speed on each attempted interval. Projection imposes the
    /// instantaneous endpoint speed. See [Simulation::integrated_inlet_payload].
    pub fn new(mut sim: Simulation, period_s: f64) -> Result<Self, Error> {
        use OpenFace::{Pressure, VelocityInlet};
        let open = sim.state.open.0;
        if !period_s.is_normal()
            || period_s <= 0.
            || sim.state.solid().is_some()
            || sim.state.profiled_inlet().is_some()
            || open.iter().flatten().flatten().count() != 2
            || !open.iter().any(|pair| {
                matches!(
                    pair,
                    [Some(VelocityInlet { .. }), Some(Pressure { .. })]
                        | [Some(Pressure { .. }), Some(VelocityInlet { .. })]
                )
            })
        {
            return Err(Error::InvalidSettings);
        }
        let frequency = divide(std::f64::consts::TAU, period_s)?;
        sim.configure_ramp(period_s, true)?;
        sim.inlet_ramp
            .as_mut()
            .ok_or(Error::InvalidInletRamp)?
            .angular_frequency = Some(frequency);
        Ok(Self(sim))
    }

    pub fn state(&self) -> &State {
        self.0.state()
    }

    /// Advance the coupled flow. Resolve each half-cycle with sufficiently
    /// short steps to capture changes in the upstream material.
    pub fn step(
        &mut self,
        requested_dt: f64,
        cancelled: impl FnMut(Stage) -> bool,
    ) -> Result<super::VoxelMaterialStepReport, Error> {
        self.0.step(requested_dt, cancelled)
    }
}

impl InletRamp {
    pub(super) fn at(self, time: f64) -> Result<OpenBoundaries, Error> {
        if let Some(omega) = self.angular_frequency {
            return self.scaled(multiply(omega, time % self.duration)?.sin());
        }
        if time >= self.duration {
            return Ok(self.target);
        }
        let s = divide(time, self.duration)?;
        let factor = multiply(multiply(s, s)?, 3. - 2. * s)?.min(1.);
        self.scaled(factor)
    }

    // Simpson's rule is exact on the cubic segment. Use positive terms
    // even when the interval is tiny compared with the elapsed time.
    fn mean(self, start: f64, dt: f64) -> Result<OpenBoundaries, Error> {
        if let Some(omega) = self.angular_frequency {
            // Midpoint times sinc avoids subtracting almost equal cosines
            // near a stroke reversal or following a stability retry.
            let half = multiply(0.5, multiply(omega, dt)?)?;
            let mid = checked(multiply(omega, start % self.duration)? + half)?;
            return self.scaled(multiply(mid.sin(), divide(half.sin(), half)?)?);
        }
        if start >= self.duration {
            return Ok(self.target);
        }
        let span = (self.duration - start).min(dt);
        let a = divide(start, self.duration)?;
        let b = divide(start + span, self.duration)?.min(1.);
        let cubic = |s: f64| s * s * (3. - 2. * s);
        let mean = (cubic(a) + 4. * cubic(0.5 * (a + b)) + cubic(b)) / 6.;
        // Any tail beyond the ramp is held at the target. Weight
        // only that tail at unity, even if the trial crossed the end.
        let factor = (span / dt) * mean + (dt - span) / dt;
        self.scaled(checked(factor.min(1.))?)
    }

    fn scaled(self, factor: f64) -> Result<OpenBoundaries, Error> {
        let mut open = self.target;
        for boundary in open.0.iter_mut().flatten().flatten() {
            if let OpenFace::VelocityInlet { speed_m_s, .. } = boundary {
                *speed_m_s = multiply(*speed_m_s, factor)?;
            }
        }
        Ok(open)
    }
}

impl Simulation {
    /// Start from rest and bring every velocity inlet smoothly to its
    /// configured speed over `duration_s` seconds. Call once before stepping
    /// or creating a refined or adaptive simulation. The body must be fixed.
    ///
    /// With s = min(time / duration, 1), the fraction of target speed is
    /// s²(3 − 2s). Transport uses the accepted start speed. Projection
    /// imposes the endpoint speed, including on retries and half steps.
    /// The initial state has zero inlet speed. Use [`Self::target_open_boundaries`]
    /// for the positive configuration accepted by the constructor.
    pub fn enable_inlet_ramp(&mut self, duration_s: f64) -> Result<(), Error> {
        self.configure_ramp(duration_s, false)
    }

    /// Host array payload in addition to the ordinary simulation for
    /// [integrated inlet transport](Self::enable_integrated_inlet_ramp).
    pub fn integrated_inlet_payload(grid: &GridGeometry) -> Result<usize, Error> {
        payload(2, 1, grid)
    }

    /// Start from rest as in [the original ramp](Self::enable_inlet_ramp),
    /// using the exact mean prescribed speed on each attempted interval
    /// for volume, mass, momentum and explicit viscous strain.
    ///
    /// A provisional projection supplies a compatible transport velocity.
    /// Convected momentum uses the sampled velocity times the mass flux,
    /// so a uniform plug transports ρ times the **square of the mean**
    /// speed per unit area and time. Final pressure still supplies the
    /// complete endpoint acceleration. Requires one additional state.
    pub fn enable_integrated_inlet_ramp(&mut self, duration_s: f64) -> Result<(), Error> {
        self.configure_ramp(duration_s, true)
    }

    /// Whether transport uses the mean speed during the inlet ramp.
    pub fn uses_integrated_inlet_ramp(&self) -> bool {
        self.transport_sample.is_some()
    }

    fn configure_ramp(&mut self, duration_s: f64, integrated: bool) -> Result<(), Error> {
        if !duration_s.is_normal()
            || duration_s <= 0.
            || self.inlet_ramp.is_some()
            || self.state.generation() != 0
            || self.state.solid_frame().is_some()
            || !self.state.open.has_velocity_inlet()
        {
            return Err(Error::InvalidInletRamp);
        }
        let ramp = InletRamp {
            duration: duration_s,
            target: self.state.open,
            angular_frequency: None,
        };
        let rest = ramp.at(0.)?;
        if integrated {
            self.allocate_sample()?;
        }
        for buffer in [&mut self.state, &mut self.candidate] {
            buffer.open = rest;
            for component in &mut buffer.velocity {
                component.fill(0.);
            }
        }
        self.inlet_ramp = Some(ramp);
        Ok(())
    }

    /// Duration of the configured startup, including after it finishes.
    pub fn inlet_ramp_duration_s(&self) -> Option<f64> {
        self.inlet_ramp.map(|ramp| ramp.duration)
    }

    /// Original open-face settings. The state's open boundaries instead
    /// give the instantaneous prescribed speeds at the accepted time.
    pub fn target_open_boundaries(&self) -> OpenBoundaries {
        self.inlet_ramp.map_or(self.state.open, |ramp| ramp.target)
    }
}

impl Simulation {
    fn allocate_sample(&mut self) -> Result<(), Error> {
        let total = |bytes| {
            self.allocated_bytes
                .checked_add(bytes)
                .ok_or(Error::CapacityOverflow)
        };
        let limit = self.config.memory_limit;
        check_limit(
            total(Self::integrated_inlet_payload(&self.state.grid)?)?,
            limit,
        )?;
        let sample = self.state.transport_sample(limit - self.allocated_bytes)?;
        let required = total(sample.allocated_bytes())?;
        check_limit(required, limit)?;
        self.allocated_bytes = required;
        self.transport_sample = Some(sample);
        Ok(())
    }

    // An interior child sees the ramp through the coarse interface even
    // when its own grid does not yet touch a prescribed physical opening.
    pub(super) fn inherit_ramp(&mut self, parent: &Simulation) -> Result<(), Error> {
        if let Some(source) = parent.inlet_ramp {
            if self.state.open.has_velocity_inlet() {
                self.configure_ramp(source.duration, parent.uses_integrated_inlet_ramp())?;
            } else if parent.uses_integrated_inlet_ramp() {
                self.allocate_sample()?;
                self.inlet_ramp = Some(InletRamp {
                    duration: source.duration,
                    target: self.state.open,
                    angular_frequency: source.angular_frequency,
                });
            }
        }
        Ok(())
    }

    pub(super) fn sampling(&self, start: &State) -> bool {
        self.transport_sample.is_some()
            && self
                .inlet_ramp
                .is_some_and(|r| r.angular_frequency.is_some() || start.time < r.duration)
    }

    pub(super) fn sample_inlet(
        &mut self,
        dt: f64,
        midpoint: Option<&State>,
        set_interface: impl FnOnce(&mut State, &State) -> Result<(), Error>,
        cancelled: &mut impl FnMut(Stage) -> bool,
    ) -> Result<(), Error> {
        let start = midpoint.unwrap_or(&self.state);
        if !self.sampling(start) {
            return Ok(());
        }
        if cancelled(Stage::BeforeTransport) {
            return Err(Error::Cancelled);
        }
        let ramp = self.inlet_ramp.ok_or(Error::InvalidInletRamp)?;
        let sample = self
            .transport_sample
            .as_mut()
            .ok_or(Error::InvalidInletRamp)?;
        sample.open = ramp.mean(start.time, dt)?;
        sample.interface_phase = start.interface_phase;
        sample.no_slip_walls = start.no_slip_walls;
        sample.planar_wall_traction = start.planar_wall_traction;
        sample.averaged_wall_traction = start.averaged_wall_traction;
        sample.prism_traction = start.prism_traction;
        sample.time = start.time;
        sample.generation = start.generation;
        sample
            .liquid_fraction
            .copy_from_slice(&start.liquid_fraction);
        for (u, v) in sample.velocity.iter_mut().zip(&start.velocity) {
            u.copy_from_slice(v);
        }
        impose_inlets(sample);
        set_interface(sample, start)?;
        // Use homogeneous pressure data: this projection is a velocity
        // correction, not a second application of the reservoir pressures.
        let projected = self.projection.project_with_face_pressure(
            sample,
            sample.velocity.each_ref().map(Vec::as_slice),
            1.,
            self.config.pressure,
            true,
            || cancelled(Stage::Projection),
        )?;
        for axis in Axis::ALL {
            sample.velocity[axis.index()].copy_from_slice(projected.velocity(axis));
        }
        // The accepted start may be at rest even when a long trial
        // reaches full speed. Limit from the most restrictive sampled
        // cell before the transport sweep can reject the first one.
        let actual = if let Some(cut) = sample.cut_cell_geometry() {
            multiply(
                dt,
                super::cut_volume_rate(sample, cut, self.transport.local.is_some())?,
            )?
        } else {
            super::regular_courant(sample, dt, true)?
        };
        if actual > 0.5 {
            Err(Error::Courant { actual, limit: 0.5 })
        } else {
            Ok(())
        }
    }

    pub(super) fn restore_start_velocity(
        &mut self,
        midpoint: Option<&State>,
        cancelled: &mut impl FnMut(Stage) -> bool,
    ) -> Result<(), Error> {
        let start = midpoint.unwrap_or(&self.state);
        if !self.sampling(start) {
            return Ok(());
        }
        let sample = self
            .transport_sample
            .as_ref()
            .ok_or(Error::InvalidInletRamp)?;
        let new_fraction = &self.candidate.liquid_fraction;
        let variable = start.materials.liquid().density() != start.materials.gas().density()
            && start.liquid_fraction() != new_fraction;
        for axis in Axis::ALL {
            let d = axis.index();
            let [nx, ny, _] = start.grid.face_counts(axis);
            let plane = nx * ny;
            for (k, outputs) in self.candidate.velocity[d]
                .chunks_exact_mut(plane)
                .enumerate()
            {
                if cancelled(Stage::Viscosity) {
                    return Err(Error::Cancelled);
                }
                let offset = k * plane;
                for (i, ((out, &at_mean), &old)) in outputs
                    .iter_mut()
                    .zip(&sample.velocity[d][offset..])
                    .zip(&start.velocity[d][offset..])
                    .enumerate()
                {
                    // Remove exactly the provisional impulse M_old (u_m − u_n)
                    // from M_new u_out. Removing M_new (u_m − u_n) would drop
                    // the momentum of displaced material during acceleration.
                    let base = checked(old + checked(*out - at_mean)?)?;
                    *out = if variable && at_mean != old {
                        let p = [i % nx, i / nx, k];
                        let m = super::face_mass(start, new_fraction, axis, p)?;
                        if m == 0. {
                            base
                        } else {
                            let previous =
                                super::face_mass(start, start.liquid_fraction(), axis, p)?;
                            let change = divide(checked(m - previous)?, m)?;
                            checked(base + multiply(change, checked(at_mean - old)?)?)?
                        }
                    } else {
                        base
                    };
                }
            }
            if variable {
                start
                    .periodic
                    .copy_seam(&start.grid, axis, &mut self.candidate.velocity[d]);
            }
        }
        Ok(())
    }
}
