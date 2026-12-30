//! Impulse accounting on one physical grid. Keep the pressure gradient
//! applied to the staggered control volumes distinct from the reconstructed
//! traction used by the solid load report.
use super::{
    VoxelMaterialError as Error, VoxelMaterialSimulation as Simulation,
    VoxelMaterialStage as Stage, VoxelMaterialState as State, VoxelMaterialStepReport as Step,
    checked, coordinate, divide, lower_plane, multiply,
};
use crate::Axis;
use crate::voxel_material::solid_load::cut_pressure;
use crate::voxel_material::{
    CutWallLoad, OpenFace, allocate, compensated, finite, finite_product, sum, sum_checked,
};

/// Cut-wall measurements for one accepted interval. Both vectors follow
/// [the geometry's patch order](crate::CutCellGeometry::walls).
#[derive(Debug, PartialEq)]
pub struct CutWallWork {
    /// The same pressure and shear samples as
    /// [the load audit](Simulation::step_with_open_wall_loads).
    pub loads: Vec<CutWallLoad>,
    /// Explicit shear dissipation per patch in watts, evaluated before
    /// diffusion. Multiply by the accepted step duration to obtain joules.
    /// This excludes bulk strains and exterior walls.
    pub shear_dissipation_w: Vec<f64>,
}

/// Integrated momentum for one accepted interval, in N·s. Vectors are
/// in world XYZ. Exterior normal quantities are signed along the positive
/// coordinate axes, indexed by `[axis][low/high]`. An impulse acts on the
/// fluid unless explicitly labelled as acting on the solid.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct OpenMomentum {
    /// Cell mass times the mean of the two staggered face speeds, summed
    /// over the wet volume. Includes the half cells at prescribed inlets.
    pub momentum_before_ns: [f64; 3],
    pub momentum_after_ns: [f64; 3],
    /// Net convective influx from the transport report.
    pub transport_ns: [f64; 3],
    /// Net staggered convective impulse through the box and across links
    /// to constrained exterior velocities.
    pub dual_exterior_ns: [f64; 3],
    /// Net staggered convective impulse across links to blocked interior faces.
    pub dual_blocked_ns: [f64; 3],
    /// Gravity applied to unconstrained staggered masses.
    pub gravity_ns: [f64; 3],
    /// Change of momentum on the prescribed inlet half cells.
    pub prescribed_change_ns: [f64; 3],
    /// Pressure used for the normal impulse in Pa. Imposed pressure at
    /// pressure openings, adjacent cell mean at constrained faces.
    /// Both entries are zero on periodic axes.
    pub pressure_pa: [[f64; 2]; 3],
    /// Face estimate for pressure loss in Pa. At a constrained boundary
    /// extrapolate from the first two pressure centres where connected.
    /// This diagnostic is separate from the discrete impulse balance.
    pub pressure_face_pa: [[f64; 2]; 3],
    /// Normal pressure impulses on the exterior, including box walls.
    pub pressure_ns: [[f64; 2]; 3],
    /// Normal viscous impulses from the explicit strain at constrained
    /// faces. Developed ends use μ (∂ₙuₙ + div u) on the remaining
    /// constrained planes. A pressure opening has zero imposed viscous traction.
    pub viscosity_ns: [[f64; 2]; 3],
    /// Normal stress estimate from the first wet layer, 2 μ ∂u_n/∂n,
    /// integrated over the plane and timestep. Diagnostic only, including
    /// at pressure openings where no viscous traction is prescribed.
    pub viscosity_trace_ns: [[f64; 2]; 3],
    /// Tangential impulse from the exterior no-slip walls.
    pub wall_shear_ns: [f64; 3],
    /// Applied tangential impulses on the fluid at the X− and X+
    /// developed channel ends, in world coordinates. Zero for reservoirs.
    pub channel_end_shear_ns: [[f64; 3]; 2],
    /// Portion of exterior and solid shear acting on fixed velocities,
    /// including prescribed inlet samples and blocked faces at corners.
    /// Signed on the fluid. These impulses do not accelerate a free mass.
    pub constrained_shear_ns: [f64; 3],
    /// Reconstructed pressure impulse on the solid.
    pub solid_pressure_ns: [f64; 3],
    /// Tangential viscous impulse on the solid.
    pub solid_viscosity_ns: [f64; 3],
    /// Additional normal reaction on the solid from bulk strains adjoining
    /// a fixed, blocked face. Separate from the tangential surface report.
    pub solid_normal_ns: [f64; 3],
    /// Impulse using the MAC pressure gradient minus the net pressure
    /// impulse inferred from the exterior and reconstructed solid loads.
    pub pressure_discretization_ns: [f64; 3],
    /// Measured stage change minus integrated through-face momentum.
    pub transport_residual_ns: [f64; 3],
    /// Measured viscous change minus exterior and tangential solid loads.
    pub viscosity_residual_ns: [f64; 3],
    /// Remaining change after accounting for gravity, prescribed half cells
    /// and exterior and reconstructed solid pressure.
    pub pressure_residual_ns: [f64; 3],
    /// Total momentum change minus net impulse using reported solid loads.
    pub residual_ns: [f64; 3],
    /// Residual with discrete pressure and the viscous constraint reactions.
    /// Includes any mismatch between actual and reported advective transfer.
    pub operator_residual_ns: [f64; 3],
    /// Remaining momentum change using the staggered convective impulses
    /// in place of the physical opening transport report.
    pub closure_ns: [f64; 3],
}

impl Simulation {
    // The audit requires uniform density and molecular viscosity. Match every reservoir as backflow can occur at either end.
    pub(super) fn open_phase(&self) -> Option<f64> {
        let state = self.state();
        let phase = *state
            .liquid_fraction
            .iter()
            .enumerate()
            .find(|(i, _)| !state.solid_index(*i))?
            .1;
        let matches = !state.open.is_empty()
            && state.frame.is_none()
            && !self.uses_local_transport()
            && !state.refinement_axes().contains(&true)
            && self.surface_tension() == 0.
            && (phase == 0. || phase == 1.)
            && state
                .open
                .0
                .iter()
                .flatten()
                .flatten()
                .all(|face| face.inflow().liquid_fraction == phase)
            && state
                .liquid_fraction
                .iter()
                .enumerate()
                .all(|(i, &f)| f == phase || state.solid_index(i));
        matches.then_some(phase)
    }

    /// Model two pressure planes as sections through a straight channel
    /// with axially invariant flow. Use this only when a developed profile
    /// is physically appropriate at both ends. The default reservoir ends
    /// instead impose zero viscous traction.
    ///
    /// This selects the viscous form μ (|∇u|² + (div u)²), with natural
    /// boundary data μ (∂ₙu + n div u) = 0. The prescribed pressure and
    /// the wall conditions on the other axes are unchanged. Call before
    /// the first step, on a pure fluid without solids, with one opposing
    /// pair of pressure faces and no other openings.
    pub fn enable_developed_pressure_ends(&mut self) -> Result<(), Error> {
        let state = self.state();
        if state.generation() != 0 || state.solid().is_some() || self.open_phase().is_none() {
            return Err(Error::UnsupportedDevelopedEnds);
        }
        let mut planes = state
            .open
            .0
            .iter()
            .enumerate()
            .filter(|(_, faces)| faces.iter().any(Option::is_some));
        let Some((
            d,
            [
                Some(OpenFace::Pressure { .. }),
                Some(OpenFace::Pressure { .. }),
            ],
        )) = planes.next()
        else {
            return Err(Error::UnsupportedDevelopedEnds);
        };
        if planes.next().is_some() {
            return Err(Error::UnsupportedDevelopedEnds);
        }
        self.state.developed_axis = Some(d);
        self.candidate.developed_axis = Some(d);
        Ok(())
    }

    /// Advance using the ordinary timestep, cancellation and retry logic,
    /// also computing a stage-resolved open-domain momentum balance.
    ///
    /// Requires a fixed, globally stepped grid, a pure phase shared by all wet cells
    /// and reservoirs, at least one opening and no capillary force. An
    /// unsupported configuration or failed audit leaves the step unpublished.
    /// No additional grid buffers are allocated. A nonzero discrepancy in
    /// a returned report is diagnostic and is not a rejection threshold.
    pub fn step_with_open_momentum(
        &mut self,
        requested_dt: f64,
        mut cancelled: impl FnMut(Stage) -> bool,
    ) -> Result<(Step, OpenMomentum), Error> {
        let mut audit = self.open_audit()?;
        let report = self.step_internal(
            requested_dt,
            &mut cancelled,
            Some(super::TrialObserver::Open(&mut audit)),
        )?;
        Ok((report, audit.result))
    }

    /// Advance as in [the opening audit](Self::step_with_open_momentum)
    /// and return the accepted pressure and interval shear on each
    /// [cut patch](crate::CutCellGeometry::walls). Requires cut geometry.
    ///
    /// The temporary output counts toward the simulation memory limit
    /// during the step. The caller owns it after a successful return.
    /// Retried samples are overwritten and cancellation returns no loads.
    pub fn step_with_open_wall_loads(
        &mut self,
        requested_dt: f64,
        mut cancelled: impl FnMut(Stage) -> bool,
    ) -> Result<(Step, OpenMomentum, Vec<CutWallLoad>), Error> {
        let (report, audit, output) =
            self.step_with_wall_output(requested_dt, &mut cancelled, false)?;
        Ok((report, audit, output.loads))
    }

    /// Advance as in [the load audit](Self::step_with_open_wall_loads)
    /// and return the dissipation of each patch's explicit shear strains.
    /// Requires fixed cut geometry without implicit wall strips and the
    /// same pure-phase opening conditions as [Self::step_with_open_momentum].
    ///
    /// The simulation budget includes both output vectors during the
    /// step. A retry replaces the previous samples. Only a successful
    /// step publishes the measurements and transfers them to the caller.
    pub fn step_with_open_wall_work(
        &mut self,
        requested_dt: f64,
        mut cancelled: impl FnMut(Stage) -> bool,
    ) -> Result<(Step, OpenMomentum, CutWallWork), Error> {
        self.step_with_wall_output(requested_dt, &mut cancelled, true)
    }

    fn step_with_wall_output(
        &mut self,
        requested_dt: f64,
        cancelled: &mut dyn FnMut(Stage) -> bool,
        with_work: bool,
    ) -> Result<(Step, OpenMomentum, CutWallWork), Error> {
        let mut audit = self.open_audit()?;
        if with_work && self.state().uses_wall_strips() {
            return Err(Error::UnsupportedOpenMomentum);
        }
        let cut = self
            .state()
            .cut_cell_geometry()
            .ok_or(Error::UnsupportedOpenMomentum)?;
        let count = cut.walls().len();
        let work_count = if with_work { count } else { 0 };
        let check = |loads: usize, powers: usize| {
            let total = loads
                .checked_mul(size_of::<CutWallLoad>())
                .and_then(|bytes| bytes.checked_add(powers.checked_mul(size_of::<f64>())?))
                .and_then(|bytes| bytes.checked_add(self.allocated_bytes()))
                .ok_or(Error::CapacityOverflow)?;
            super::check_limit(total, self.config.memory_limit)
        };
        check(count, work_count)?;
        audit
            .loads
            .try_reserve_exact(count)
            .map_err(|_| Error::AllocationFailed)?;
        audit.shear_dissipation_w = allocate(work_count)?;
        check(audit.loads.capacity(), audit.shear_dissipation_w.capacity())?;
        audit.loads.resize(count, CutWallLoad::default());
        let report = self.step_internal(
            requested_dt,
            cancelled,
            Some(super::TrialObserver::Open(&mut audit)),
        )?;
        let output = CutWallWork {
            loads: audit.loads,
            shear_dissipation_w: audit.shear_dissipation_w,
        };
        Ok((report, audit.result, output))
    }

    pub(super) fn open_audit(&self) -> Result<Audit, Error> {
        let state = self.state();
        let phase = self.open_phase().ok_or(Error::UnsupportedOpenMomentum)?;
        Ok(Audit {
            aligned: Vec::new(),
            loads: Vec::new(),
            shear_dissipation_w: Vec::new(),
            rho: state.materials.density(phase),
            mu: state.materials.viscosity(phase),
            result: OpenMomentum::default(),
            sampled: None,
            transported: [0.; 3],
            diffused: [0.; 3],
        })
    }
}

// Scratch belongs to the call. Rebuild the data on every retry and
// expose only the result from the accepted trial.
pub(super) struct Audit {
    pub(super) aligned: Vec<super::AlignedWallLoad>,
    rho: f64,
    mu: f64,
    pub(super) result: OpenMomentum,
    loads: Vec<CutWallLoad>,
    shear_dissipation_w: Vec<f64>,
    sampled: Option<[f64; 3]>,
    transported: [f64; 3],
    diffused: [f64; 3],
}

fn volume(state: &State, i: usize) -> f64 {
    if state.solid_index(i) {
        0.
    } else {
        state.wet_volume(i)
    }
}

fn momentum(state: &State, rho: f64) -> Result<[f64; 3], Error> {
    let grid = state.geometry();
    let mut result = [0.; 3];
    for axis in Axis::ALL {
        let d = axis.index();
        let speed = state.velocity(axis);
        // This is a diagnostic integral. A normal face speed times a
        // small cell mass can be subnormal even when the total is normal.
        // Keep gradual underflow in the sum, including its correction.
        let terms = (0..grid.cell_len()).map(|i| {
            let mut p = coordinate(grid, i);
            let low = speed[grid.face_unchecked(axis, p)];
            p[d] += 1;
            let high = speed[grid.face_unchecked(axis, p)];
            finite_product(multiply(rho, volume(state, i))?, 0.5 * low + 0.5 * high)
        });
        result[d] = compensated(terms, finite)?;
    }
    Ok(result)
}

impl Audit {
    pub(super) fn kinematic_viscosity(&self) -> Result<f64, Error> {
        divide(self.mu, self.rho)
    }

    pub(super) fn strip_loads(&mut self, shear: &[[f64; 3]]) {
        for (load, &stress) in self.loads.iter_mut().zip(shear) {
            load.shear_pa = stress;
        }
    }

    pub(super) fn before_viscosity(
        &mut self,
        state: &State,
        dt: f64,
        sample: Option<&State>,
        viscosity: &super::MaterialViscosityWorkspace,
    ) -> Result<(), Error> {
        self.result = OpenMomentum::default();
        self.sampled = sample.map(|s| momentum(s, self.rho)).transpose()?;
        self.transported = momentum(state, self.rho)?;
        self.result.channel_end_shear_ns = viscosity.end_shear_impulse(state, dt)?;
        for load in &mut self.aligned {
            load.sample_shear(state, self.mu)?;
        }
        // Use the same stencil and pre-diffusion velocity as the strain
        // operator. Sampling after projection would give endpoint shear.
        if !self.shear_dissipation_w.is_empty() {
            let output = self.loads.iter_mut().zip(&mut self.shear_dissipation_w);
            for ((load, power), sample) in output.zip(state.cut_wall_shear_work()) {
                (load.shear_pa, *power) = sample?;
            }
        } else if !state.uses_wall_strips() {
            for (load, sample) in self.loads.iter_mut().zip(state.cut_wall_shear_pa()) {
                load.shear_pa = sample?.1;
            }
        }
        if self.mu == 0. {
            return Ok(());
        }
        // A normal row contributes opposite impulses at its two faces.
        // Only a constrained endpoint leaves an uncancelled force. At
        // pressure openings both endpoints are active. The tangential
        // interior rows require four active samples and cancel in pairs.
        let grid = state.geometry();
        for axis in Axis::ALL {
            let d = axis.index();
            let h = grid.spacing()[d];
            let n = grid.counts()[d];
            let u = state.velocity(axis);
            let coefficient = |mu| divide(multiply(2. * mu, dt)?, h * h);
            self.result.constrained_shear_ns[d] = constrained_shear(state, d, self.mu, dt)?;
            for i in 0..grid.cell_len() {
                let wet = volume(state, i);
                if wet == 0. {
                    continue;
                }
                let lo = coordinate(grid, i);
                let mut hi = lo;
                hi[d] += 1;
                let active = |mut p: [usize; 3]| {
                    p[d] = state.periodic.canonical_face(d, p[d], n);
                    state.face_active(axis, p)
                };
                let low_active = active(lo);
                let high_active = active(hi);
                let boundary = !state.periodic.0[d] && (lo[d] == 0 || hi[d] == n);
                if low_active == high_active && !boundary {
                    continue;
                }
                let du =
                    checked(u[grid.face_unchecked(axis, hi)] - u[grid.face_unchecked(axis, lo)])?;
                let weight = coefficient(viscosity.bulk_viscosity(state, i))?;
                let strain = multiply(multiply(weight, wet)?, du)?;
                if boundary {
                    let high = hi[d] == n;
                    let value = &mut self.result.viscosity_trace_ns[d][usize::from(high)];
                    *value = checked(*value + if high { strain } else { -strain })?;
                }
                if low_active == high_active {
                    continue;
                }
                // With developed ends the fixed-wall reaction also
                // contains the two transverse normal gradients. Keep the
                // physical 2μ∂ₙuₙ estimate above for both formulations.
                let applied = if state.developed_axis.is_some() {
                    let transverse =
                        sum_checked(Axis::ALL.into_iter().filter(|&a| a != axis).map(|a| {
                            let mut q = lo;
                            q[a.index()] += 1;
                            let v = state.velocity(a);
                            let diff = checked(
                                v[grid.face_unchecked(a, q)] - v[grid.face_unchecked(a, lo)],
                            )?;
                            divide(diff, grid.spacing()[a.index()])
                        }))?;
                    let weight = multiply(divide(multiply(self.mu, dt)?, h)?, wet)?;
                    checked(strain + multiply(weight, transverse)?)?
                } else {
                    strain
                };
                let impulse = if low_active { applied } else { -applied };
                let fixed = if low_active { hi } else { lo };
                if !state.periodic.0[d] && (fixed[d] == 0 || fixed[d] == n) {
                    let value = &mut self.result.viscosity_ns[d][usize::from(low_active)];
                    *value = checked(*value + impulse)?;
                } else {
                    let value = &mut self.result.solid_normal_ns[d];
                    *value = checked(*value - impulse)?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn after_viscosity(&mut self, state: &State) -> Result<(), Error> {
        self.diffused = momentum(state, self.rho)?;
        Ok(())
    }

    pub(super) fn transport(&mut self, exterior: [f64; 3], blocked: [f64; 3]) {
        self.result.dual_exterior_ns = exterior;
        self.result.dual_blocked_ns = blocked;
    }

    pub(super) fn finish(
        &mut self,
        start: &State,
        end: &State,
        step: &Step,
        gravity: [f64; 3],
    ) -> Result<(), Error> {
        for load in &mut self.aligned {
            load.sample_pressure(end)?;
        }
        if !self.loads.is_empty() {
            let cut = end.cut_cell_geometry().ok_or(Error::GeometryMismatch)?;
            for (load, wall) in self.loads.iter_mut().zip(cut.walls()) {
                load.cell_pressure_pa = end.pressure[wall.cell];
                load.pressure_pa = cut_pressure(end, cut, wall)?.0;
            }
        }
        let dt = step.dt;
        let r = &mut self.result;
        r.momentum_before_ns = momentum(start, self.rho)?;
        r.momentum_after_ns = momentum(end, self.rho)?;
        for axis in Axis::ALL {
            let d = axis.index();
            let pressure = r.pressure_impulse(start, end, axis, dt, self.rho)?;
            let normal = sum(r.viscosity_ns[d].into_iter())?;
            r.gravity_ns[d] = gravity_impulse(end, axis, gravity[d], dt, self.rho)?;
            r.transport_ns[d] =
                sum_checked(step.transport.open_exchange.iter().flatten().map(|face| {
                    checked(face.momentum_in_kg_m_s[d] - face.momentum_out_kg_m_s[d])
                }))?;
            let tangential = sum(step
                .viscosity
                .domain_wall_force_n
                .iter()
                .flatten()
                .map(|force| force[d]))?;
            r.wall_shear_ns[d] = multiply(-dt, tangential)?;
            r.constrained_shear_ns[d] = checked(
                r.constrained_shear_ns[d]
                    - multiply(dt, step.viscosity.constrained_solid_shear_n[d])?,
            )?;
            if let Some(solid) = step.solid_load {
                r.solid_pressure_ns[d] = multiply(dt, solid.pressure.force_n[d])?;
                r.solid_viscosity_ns[d] = multiply(dt, solid.viscosity.force_n[d])?;
            }
            let exterior = sum(r.pressure_ns[d].into_iter())?;
            let surface = checked(exterior - r.solid_pressure_ns[d])?;
            r.pressure_discretization_ns[d] = checked(pressure - surface)?;
            let viscous = sum([
                normal,
                r.wall_shear_ns[d],
                -r.solid_viscosity_ns[d],
                r.channel_end_shear_ns[0][d],
                r.channel_end_shear_ns[1][d],
            ]
            .into_iter())?;
            let projected = sum([r.gravity_ns[d], r.prescribed_change_ns[d], surface].into_iter())?;
            // The projected transport sample is a quadrature point. Its
            // change from the start cancels before physical acceleration.
            let sampled = self.sampled.unwrap_or(r.momentum_before_ns)[d];
            let shift = checked(sampled - r.momentum_before_ns[d])?;
            r.transport_residual_ns[d] =
                checked(self.transported[d] - sampled - r.transport_ns[d])?;
            r.viscosity_residual_ns[d] = checked(self.diffused[d] - self.transported[d] - viscous)?;
            r.pressure_residual_ns[d] =
                checked(r.momentum_after_ns[d] - self.diffused[d] + shift - projected)?;
            r.residual_ns[d] = sum([
                r.momentum_after_ns[d],
                -r.momentum_before_ns[d],
                -r.transport_ns[d],
                -viscous,
                -projected,
            ]
            .into_iter())?;
            r.operator_residual_ns[d] = sum([
                r.residual_ns[d],
                -r.pressure_discretization_ns[d],
                r.solid_normal_ns[d],
                r.constrained_shear_ns[d],
            ]
            .into_iter())?;
            r.closure_ns[d] = sum([
                r.operator_residual_ns[d],
                r.transport_ns[d],
                -r.dual_exterior_ns[d],
                -r.dual_blocked_ns[d],
            ]
            .into_iter())?;
        }
        Ok(())
    }
}

// At a no-slip wall each panel contributes μ V / h² at both tangential
// samples. The one on a prescribed inlet is included in the wall load,
// although its velocity is imposed. At a step, covered samples have zero speed.
fn constrained_shear(state: &State, tangent: usize, mu: f64, dt: f64) -> Result<f64, Error> {
    let grid = state.geometry();
    let mut reaction = 0.;
    for (side, inlet) in state.open.0[tangent].into_iter().enumerate() {
        let Some(speed) = inlet.and_then(|face| face.prescribed_speed(side)) else {
            continue;
        };
        for (d, walls) in state.no_slip_walls.0.iter().enumerate() {
            if d == tangent || !walls.contains(&true) {
                continue;
            }
            let panels = grid.cell_len() / grid.counts()[d] / grid.counts()[tangent];
            let count = panels * walls.iter().filter(|&&enabled| enabled).count();
            let h = grid.spacing()[d];
            let stiffness = multiply(mu, divide(grid.cell_volume(), h * h)?)?;
            let impulse = if state.backward_step_cells().is_some()
                || state.profiled_inlet() == Some((Axis::ALL[tangent], side == 1))
            {
                let n = grid.counts();
                let span = 3 - d - tangent;
                let mut total = 0.;
                for (wall, &enabled) in walls.iter().enumerate() {
                    if enabled {
                        let mut p = [0; 3];
                        p[d] = wall * (n[d] - 1);
                        p[tangent] = side * n[tangent];
                        for i in 0..panels {
                            p[span] = i;
                            total = checked(
                                total
                                    + state.velocity[tangent]
                                        [grid.face_unchecked(Axis::ALL[tangent], p)],
                            )?;
                        }
                    }
                }
                multiply(multiply(stiffness, total)?, dt)?
            } else {
                multiply(multiply(stiffness, speed)?, dt * count as f64)?
            };
            reaction = checked(reaction - impulse)?;
        }
    }
    Ok(reaction)
}

impl OpenMomentum {
    // Integrate the pressure gradient on active dual masses. Interior
    // differences use one grid spacing and a volume of (Vlo + Vhi)/2.
    // Dirichlet openings use half a spacing and half a full cell.
    fn pressure_impulse(
        &mut self,
        start: &State,
        end: &State,
        axis: Axis,
        dt: f64,
        rho: f64,
    ) -> Result<f64, Error> {
        let grid = end.geometry();
        let d = axis.index();
        let n = grid.counts()[d];
        let h = grid.spacing()[d];
        let p = &end.pressure;
        let interior = sum_checked((0..grid.cell_len()).map(|i| {
            let mut face = coordinate(grid, i);
            if !end.interior_face(axis, face) {
                return Ok(0.);
            }
            face[d] = end.periodic.previous(d, face[d], n);
            let j = grid.cell_unchecked(face);
            let area = divide(0.5 * (end.wet_volume(i) + end.wet_volume(j)), h)?;
            multiply(area, checked(p[j] - p[i])?)
        }))?;
        let mut impulse = multiply(interior, dt)?;
        if end.periodic.0[d] {
            return Ok(impulse);
        }
        for side in 0..2 {
            // An attached step covers part of the inlet and lower floor.
            // Only exposed panels contribute to a pressure mean or impulse.
            let count = if side == 0 && end.backward_step_cells().is_some() {
                lower_plane(grid, d).filter(|p| !end.solid_cell(*p)).count()
            } else {
                grid.cell_len() / n
            } as f64;
            let area = multiply(divide(grid.cell_volume(), h)?, count)?;
            let boundary = end.open.0[d][side];
            let sign = if side == 0 { 1. } else { -1. };
            let mean = |extrapolate: bool| {
                let total = sum_checked(lower_plane(grid, d).map(|mut cell| {
                    cell[d] = side * (n - 1);
                    if end.solid_cell(cell) {
                        return Ok(0.);
                    }
                    let near = p[grid.cell_unchecked(cell)];
                    if !extrapolate {
                        return Ok(near);
                    }
                    let mut face = cell;
                    face[d] += 1 - side;
                    if !end.interior_face(axis, face) {
                        return Ok(near);
                    }
                    cell[d] = if side == 0 { 1 } else { n - 2 };
                    let other = p[grid.cell_unchecked(cell)];
                    checked(near + 0.5 * (near - other))
                }))?;
                divide(total, count)
            };
            let near = mean(false)?;
            let applied = if let Some(OpenFace::Pressure { pressure_pa, .. }) = boundary {
                let correction = multiply(sign * area, checked(pressure_pa - near)?)?;
                impulse = checked(impulse + multiply(dt, correction)?)?;
                self.pressure_face_pa[d][side] = pressure_pa;
                pressure_pa
            } else {
                self.pressure_face_pa[d][side] = mean(true)?;
                if let Some(OpenFace::VelocityInlet { speed_m_s, .. }) = boundary {
                    let Some(OpenFace::VelocityInlet { speed_m_s: old, .. }) =
                        start.open.0[d][side]
                    else {
                        return Err(Error::UnsupportedOpenMomentum);
                    };
                    let mass = multiply(multiply(rho, area)?, 0.5 * h)?;
                    let change = multiply(sign * mass, checked(speed_m_s - old)?)?;
                    self.prescribed_change_ns[d] = checked(self.prescribed_change_ns[d] + change)?;
                }
                near
            };
            self.pressure_pa[d][side] = applied;
            self.pressure_ns[d][side] = multiply(multiply(sign * area, dt)?, applied)?;
        }
        Ok(impulse)
    }
}

fn gravity_impulse(
    state: &State,
    axis: Axis,
    acceleration: f64,
    dt: f64,
    rho: f64,
) -> Result<f64, Error> {
    if acceleration == 0. {
        return Ok(0.);
    }
    let grid = state.geometry();
    let d = axis.index();
    let n = grid.counts()[d];
    let active_volume = sum_checked((0..grid.cell_len()).map(|i| {
        let p = coordinate(grid, i);
        let mut hi = p;
        hi[d] = state.periodic.canonical_face(d, p[d] + 1, n);
        let active =
            usize::from(state.face_active(axis, p)) + usize::from(state.face_active(axis, hi));
        multiply(0.5 * active as f64, volume(state, i))
    }))?;
    multiply(multiply(active_volume, rho)?, multiply(acceleration, dt)?)
}

#[cfg(test)]
mod tests {
    use super::{Error, State, momentum};
    use crate::GridGeometry;
    use crate::voxel_material::{MaterialPair, MaterialProperties};

    #[test]
    fn transverse_momentum_keeps_small_terms_in_the_open_audit() {
        let grid = GridGeometry::new([4; 3], [0.25; 3], [0.; 3]).unwrap();
        let fluid = MaterialProperties::new(1., 0.01).unwrap();
        let mut state = State::new_with_periodic_axes(
            grid,
            MaterialPair::new(fluid, fluid),
            &[1.; 64],
            [false, false, true],
            1 << 20,
        )
        .unwrap();
        // Each Z cell contribution is subnormal, their sum is normal.
        let speed = 4. * f64::MIN_POSITIVE;
        state.velocity[2].fill(speed);
        assert_eq!(momentum(&state, 1.).unwrap(), [0., 0., speed]);
        state.velocity[2][1] = f64::INFINITY;
        assert_eq!(momentum(&state, 1.), Err(Error::ArithmeticFailure));
    }
}
