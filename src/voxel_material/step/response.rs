//! Pressure force on a selected part of the cut wall. The adjoint
//! maps predictor face velocities to a scalar load in one reduction
//! per stage, even when many different steps use the same operator.
use super::{
    VoxelMaterialError as Error, VoxelMaterialSimulation as Simulation, VoxelMaterialState as State,
};
use crate::voxel_material::{WallStripRegion, viscosity::WallStripAudit};
use crate::voxel_material::{
    capacity, check_limit, checked, divide, faces, multiply, payload,
    solid_load::{balance, cut_pressure, cut_pressure_transpose},
    sum, sum_checked,
};
use crate::{Axis, CutCellWall};

/// Contributions to a selected Cartesian pressure force on the solid
/// over an accepted interval. All quantities are in N except the patch
/// count. Vector entries separate contributions from X, Y and Z predictor
/// velocities to the *same scalar force*. They are not a force vector.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CutPressureResponse {
    /// Number of selected geometric patches, including any zero projections.
    pub patches: usize,
    /// True when the target is the pressure reaction inferred from
    /// staggered momentum across the whole solid.
    pub applied: bool,
    /// Pressure force for the selected surface or applied target.
    pub force_n: f64,
    /// Force using the neighbouring cell pressures without extrapolation.
    pub cell_force_n: f64,
    /// Pressure boundary data on the right-hand side.
    pub prescribed_n: f64,
    /// Contribution from divergence left in the last accepted velocity.
    pub prior_n: [f64; 3],
    /// Change during advective transport relative to its input.
    pub transport_n: [f64; 3],
    /// All viscous velocity changes, including the resolved wall layers.
    pub viscosity_n: [f64; 3],
    /// Gravity on active velocity faces.
    pub forcing_n: [f64; 3],
    /// Change in prescribed normal velocity over the interval.
    pub inlet_n: [f64; 3],
    /// Subset of viscosity from the implicit strip step, grouped by
    /// wall normal axis, including transverse updates. Do not add twice.
    pub strip_n: [f64; 3],
    /// Portion of strip_n from the actual change on shared normal
    /// velocities after accumulating the transverse impulses. Grouped by
    /// source wall normal. The remainder comes from primary velocities.
    pub strip_transverse_n: [f64; 3],
    /// Direct contribution of the stationary-wall link in each strip.
    /// Grouped by wall normal like strip_n. The difference is internal
    /// transfer between refined layers and their coarse neighbours.
    pub strip_wall_n: [f64; 3],
    /// Explicit cut traction outside the strips, grouped by normal.
    /// Includes full-cell traction on axis-aligned walls.
    pub fallback_n: [f64; 3],
    /// Explicit cut traction on non-axis-aligned patches.
    pub oblique_n: f64,
    /// Actual force minus prescribed, prior, transport, viscosity,
    /// forcing and inlet terms. Includes primal and adjoint solve errors.
    pub residual_n: f64,
}

pub(super) struct Response {
    axis: Axis,
    applied: bool,
    patches: Vec<usize>,
    weights: [Vec<f64>; 3],
    inlet: [[f64; 2]; 3],
    prescribed: f64,
    gravity: [f64; 3],
    // Unpublished and reset on every attempt.
    trial: CutPressureResponse,
    audit: Option<WallStripAudit>,
}

impl Simulation {
    /// Resolve the pressure force along `axis` on the selected solid
    /// patches into contributions from the predictor stages. Calls the
    /// selector once per patch in geometry order and solves one adjoint
    /// system on the simulation's pressure backend. Subsequent accepted
    /// reports contain [the decomposition](super::VoxelMaterialStepReport::pressure_response).
    ///
    /// Requires one stationary cut mesh with a pressure opening and one
    /// pure fluid including the incoming reservoirs. The probe uses one
    /// face field and a patch index list. Selection cannot change after
    /// setup. It has no effect on the equations or on recording playback.
    pub fn enable_cut_pressure_response(
        &mut self,
        axis: Axis,
        select: impl FnMut(&CutCellWall) -> bool,
        cancelled: impl FnMut() -> bool,
    ) -> Result<(), Error> {
        self.configure_pressure_response(axis, Some(select), cancelled)
    }

    /// Decompose the pressure impulse acting on the whole solid along
    /// one axis, inferred from the staggered velocity update. The force
    /// corresponds to exterior pressure impulse minus fluid pressure
    /// impulse divided by dt. The surface load report is unchanged.
    /// Uses the same workspace, guards and single probe slot as
    /// [Self::enable_cut_pressure_response].
    pub fn enable_applied_pressure_response(
        &mut self,
        axis: Axis,
        cancelled: impl FnMut() -> bool,
    ) -> Result<(), Error> {
        self.configure_pressure_response(axis, None::<fn(&CutCellWall) -> bool>, cancelled)
    }

    fn configure_pressure_response(
        &mut self,
        axis: Axis,
        select: Option<impl FnMut(&CutCellWall) -> bool>,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<(), Error> {
        let state = &self.state;
        let cut = state
            .cut_cell_geometry()
            .ok_or(Error::UnsupportedPressureResponse)?;
        if self.response.is_some()
            || self.open_phase().is_none()
            || self.transport.diffusion.is_some()
        {
            return Err(Error::UnsupportedPressureResponse);
        }
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let grid = &state.grid;
        let required = |field: usize, count: usize| {
            let bytes = count
                .checked_mul(size_of::<usize>())
                .and_then(|n| n.checked_add(field))
                .and_then(|n| n.checked_add(self.allocated_bytes))
                .ok_or(Error::CapacityOverflow)?;
            check_limit(bytes, self.config.memory_limit)?;
            Ok::<_, Error>(bytes)
        };
        let applied = select.is_none();
        let count = if applied { 0 } else { cut.walls().len() };
        required(payload(0, 1, grid)?, count)?;
        let mut patches = Vec::new();
        patches
            .try_reserve_exact(count)
            .map_err(|_| Error::AllocationFailed)?;
        let mut weights = faces(grid)?;
        let bytes = required(capacity(weights.iter())?, patches.capacity())?;
        let mut index = 0;
        let (adjoint, prescribed) = self.projection.load_adjoint(
            state,
            |rhs| match select {
                None => balance::transpose(state, axis, rhs),
                Some(mut choose) => cut_pressure_transpose(
                    state,
                    axis,
                    |wall| {
                        let include = choose(wall);
                        if include {
                            patches.push(index);
                        }
                        index += 1;
                        include
                    },
                    rhs,
                ),
            },
            self.config.pressure,
            &mut cancelled,
        )?;
        let mut inlet = [[0.; 2]; 3];
        let mut gravity = [0.; 3];
        for a in Axis::ALL {
            let d = a.index();
            let [nx, ny, nz] = grid.face_counts(a);
            let count = grid.counts()[d];
            let apertures = cut.open_areas(a);
            for k in 0..nz {
                if cancelled() {
                    return Err(Error::Cancelled);
                }
                for j in 0..ny {
                    for i in 0..nx {
                        let p = [i, j, k];
                        let f = grid.face_unchecked(a, p);
                        if apertures[f] == 0. || (state.periodic.0[d] && p[d] == count) {
                            continue;
                        }
                        // A face contributes +Au to the cell on its high
                        // side and -Au on its low side in the integrated RHS.
                        let hi = if p[d] == count {
                            0.
                        } else {
                            adjoint[grid.cell_unchecked(p)]
                        };
                        let lo = if p[d] == 0 && !state.periodic.0[d] {
                            0.
                        } else {
                            let mut q = p;
                            q[d] = state.periodic.previous(d, p[d], count);
                            adjoint[grid.cell_unchecked(q)]
                        };
                        let weight = multiply(apertures[f], checked(hi - lo)?)?;
                        weights[d][f] = weight;
                        if state.face_active(a, p) {
                            gravity[d] = checked(gravity[d] + weight * self.config.gravity[d])?;
                        } else if p[d] == 0 || p[d] == count {
                            let slot = &mut inlet[d][usize::from(p[d] == count)];
                            *slot = checked(*slot + weight)?;
                        }
                    }
                }
            }
        }
        self.response = Some(Response {
            axis,
            applied,
            patches,
            weights,
            inlet,
            prescribed,
            gravity,
            trial: Default::default(),
            audit: None,
        });
        self.allocated_bytes = bytes;
        Ok(())
    }

    /// Also resolve direct traction by the eligibility of each tangential
    /// half footprint. Requires axis-aligned walls and both wall strips
    /// and a pressure response. Allocations precede publication.
    pub fn enable_wall_strip_audit(&mut self) -> Result<(), Error> {
        self.configure_wall_audit(false)
    }

    /// Enable [Self::wall_strip_audit] and record contributions to the
    /// selected pressure force by source patch. Choose this in place of
    /// [Self::enable_wall_strip_audit]. Extra storage includes seven
    /// scalars per retained column and two patch result buffers.
    pub fn enable_wall_source_audit(&mut self) -> Result<(), Error> {
        self.configure_wall_audit(true)
    }

    fn configure_wall_audit(&mut self, sources: bool) -> Result<(), Error> {
        let (Some(response), Some(strips)) = (&mut self.response, &mut self.strips) else {
            return Err(Error::UnsupportedWallStripAudit);
        };
        if response.audit.is_some() {
            return Err(Error::UnsupportedWallStripAudit);
        }
        let limit = self.config.memory_limit - self.allocated_bytes;
        let (mut audit, mut bytes) = WallStripAudit::new(&self.state, strips, limit)?;
        if sources {
            audit.enable_sources(strips, &mut bytes, limit)?;
        }
        self.allocated_bytes += bytes;
        response.audit = Some(audit);
        Ok(())
    }

    /// Latest accepted totals since [Self::enable_wall_strip_audit].
    /// First index is the X, Y or Z wall normal, including both signs.
    /// Second index is refined, edge, margin, conflict or other, in order.
    /// Each group describes a share of the direct wall term in the
    /// [CutPressureResponse] for the same step. See [WallStripRegion].
    pub fn wall_strip_audit(&self) -> Option<&[[WallStripRegion; 5]; 3]> {
        self.response.as_ref()?.audit.as_ref()?.accepted()
    }

    /// Latest accepted [source breakdown](super::super::WallSourceResponse)
    /// in cut-wall order. Requires [Self::enable_wall_source_audit].
    pub fn wall_source_audit(&self) -> Option<&[super::super::WallSourceResponse]> {
        self.response.as_ref()?.audit.as_ref()?.accepted_sources()
    }

    /// Weights for velocity component `axis` in MAC order, including
    /// apertures. The dot product with a predictor velocity change gives
    /// the selected pressure impulse (N·s). Periodic high copies have zero
    /// weight. Add the contributions of all three axes for a vector field.
    pub fn cut_pressure_impulse_weights(&self, axis: Axis) -> Option<&[f64]> {
        self.response
            .as_ref()
            .map(|r| r.weights[axis.index()].as_slice())
    }
}

impl Response {
    pub(super) fn commit(&mut self) {
        if let Some(audit) = &mut self.audit {
            audit.commit();
        }
    }

    fn project(&self, state: &State, dt: f64) -> Result<[f64; 3], Error> {
        let mut force = [0.; 3];
        for (d, value) in force.iter_mut().enumerate() {
            let products = self.weights[d]
                .iter()
                .zip(&state.velocity[d])
                .map(|(&w, &u)| multiply(w, u));
            *value = divide(sum_checked(products)?, dt)?;
        }
        Ok(force)
    }

    pub(super) fn before_viscosity(
        &mut self,
        start: &State,
        sample: Option<&State>,
        transported: &State,
        dt: f64,
    ) -> Result<(), Error> {
        let prior_n = self.project(start, dt)?;
        let input = match sample {
            Some(s) => self.project(s, dt)?,
            None => prior_n,
        };
        let advected = self.project(transported, dt)?;
        let (fallback_n, oblique_n) =
            transported.cut_traction_response(&self.weights, self.audit.as_mut())?;
        self.trial = CutPressureResponse {
            applied: self.applied,
            patches: if self.applied {
                start
                    .cut_cell_geometry()
                    .ok_or(Error::GeometryMismatch)?
                    .walls()
                    .len()
            } else {
                self.patches.len()
            },
            prescribed_n: self.prescribed,
            prior_n,
            forcing_n: self.gravity,
            fallback_n,
            oblique_n,
            viscosity_n: advected.map(|v| -v),
            ..Default::default()
        };
        for d in 0..3 {
            self.trial.transport_n[d] = checked(advected[d] - input[d])?;
        }
        Ok(())
    }

    pub(super) fn strip_change(&mut self, normal: usize, component: usize, f: usize, change: f64) {
        let impulse = self.weights[component][f] * change;
        self.trial.strip_n[normal] += impulse;
        if normal == component {
            self.trial.strip_transverse_n[normal] += impulse;
        }
    }

    pub(super) fn after_viscosity(
        &mut self,
        state: &State,
        dt: f64,
        strips: Option<&crate::voxel_material::viscosity::WallStrips>,
    ) -> Result<(), Error> {
        if let Some(strips) = strips {
            self.trial.strip_wall_n =
                strips.traction_response(state, &self.weights, dt, self.audit.as_mut())?;
            if let Some(rows) = self.audit.as_mut().and_then(WallStripAudit::trial_sources) {
                strips.project_sources(state, &self.weights, dt, rows)?;
            }
        }
        for (d, force) in self.project(state, dt)?.into_iter().enumerate() {
            self.trial.viscosity_n[d] = checked(self.trial.viscosity_n[d] + force)?;
            self.trial.strip_n[d] = divide(self.trial.strip_n[d], dt)?;
            self.trial.strip_transverse_n[d] = divide(self.trial.strip_transverse_n[d], dt)?;
        }
        Ok(())
    }

    pub(super) fn finish(
        &self,
        start: &State,
        end: &State,
        dt: f64,
    ) -> Result<CutPressureResponse, Error> {
        let cut = end.cut_cell_geometry().ok_or(Error::GeometryMismatch)?;
        let mut r = self.trial;
        for d in 0..3 {
            for side in 0..2 {
                let speed = |s: &State| {
                    s.open.0[d][side]
                        .and_then(|f| f.prescribed_speed(side))
                        .unwrap_or(0.)
                };
                let change = checked(speed(end) - speed(start))?;
                r.inlet_n[d] =
                    checked(r.inlet_n[d] + divide(multiply(self.inlet[d][side], change)?, dt)?)?;
            }
        }
        let d = self.axis.index();
        if self.applied {
            r.cell_force_n = sum_checked(
                cut.walls()
                    .iter()
                    .map(|w| multiply(-w.area_vector_m2[d], end.pressure[w.cell])),
            )?;
            r.force_n = sum_checked(
                cut.walls()
                    .iter()
                    .map(|w| Ok(balance::applied(cut, w, &end.pressure)?[d])),
            )?;
        } else {
            for &i in &self.patches {
                let wall = &cut.walls()[i];
                let area = -wall.area_vector_m2[d];
                r.cell_force_n =
                    checked(r.cell_force_n + multiply(area, end.pressure[wall.cell])?)?;
                r.force_n = checked(r.force_n + multiply(area, cut_pressure(end, cut, wall)?.0)?)?;
            }
        }
        let terms = [
            r.prior_n,
            r.transport_n,
            r.viscosity_n,
            r.forcing_n,
            r.inlet_n,
        ];
        r.residual_n = sum([r.force_n, -r.prescribed_n]
            .into_iter()
            .chain(terms.into_iter().flatten().map(|v| -v)))?;
        Ok(r)
    }
}
