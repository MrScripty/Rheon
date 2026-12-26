//! Pressure on the individual wet controls of a partitioned cut voxel.
use super::{MaterialProjectionWorkspace, SweepProjection};
use crate::cut_cell::{MAX_PARTS, fragments::FragmentGeometry};
use crate::voxel_material::moving::Walls;
use crate::voxel_material::ordered::fill;
use crate::voxel_material::{VoxelMaterialError as Error, VoxelMaterialState as State};
use crate::{CutCellGeometry, PressureSettings};

type Parts = [f64; MAX_PARTS];

/// Panel order is all Cartesian apertures, then all internal partition
/// links. Positive velocity points from the first owner to the second.
#[derive(Clone, Copy)]
pub(in crate::voxel_material) struct FragmentInput<'a> {
    pub old: &'a FragmentGeometry,
    pub next: &'a FragmentGeometry,
    pub fractions: &'a [Parts],
    pub velocity_m_s: &'a [f64],
    pub homogeneous: bool,
    /// All velocities, also on closed faces, are relative to a frame with
    /// a constant velocity. Only valid between two poses.
    pub moving_frame: bool,
    pub scratch_limit: usize,
}

#[derive(Clone, Copy, Debug, Default)]
pub(in crate::voxel_material) struct FragmentFlow {
    pub rate_m3_s: f64,
    pub velocity_m_s: f64,
}

pub(in crate::voxel_material) struct FragmentProjection<'a> {
    pub base: SweepProjection<'a>,
    pub patches: Vec<FragmentFlow>,
    pub pressure: Vec<Parts>,
    pub allocated_bytes: usize,
}

pub(in crate::voxel_material) mod coupling;
mod graph;
mod reduction;
#[cfg(test)]
mod tests;

use super::{
    PressureSolver, ProjectionReport, open_boundary, projection_error,
    rigid::WallTerm,
    swept::{Openings, Sweep},
};
use crate::voxel_material::{check_limit, checked, coordinate, divide, multiply, sum};
use crate::{OperatorError, PressureError, PressureOperator};
use coupling::{Coupling, FreeWall, PartColumns, difference};
use graph::Graph;
use reduction::Elimination;

/// Caller supplies the remaining budget after both physical poses,
/// layouts and existing projection workspace have been counted.
struct Budget {
    limit: usize,
    used: usize,
}

impl Budget {
    fn array<T: Default + Clone>(&mut self, count: usize) -> Result<Vec<T>, Error> {
        let required = |n: usize| {
            n.checked_mul(size_of::<T>())
                .and_then(|bytes| self.used.checked_add(bytes))
                .ok_or(Error::CapacityOverflow)
        };
        check_limit(required(count)?, self.limit)?;
        let mut values = Vec::new();
        values
            .try_reserve_exact(count)
            .map_err(|_| Error::AllocationFailed)?;
        self.used = required(values.capacity())?;
        check_limit(self.used, self.limit)?;
        values.resize(count, T::default());
        Ok(values)
    }
}

impl MaterialProjectionWorkspace {
    pub(in crate::voxel_material) fn project_fragment_sweep(
        &mut self,
        state: &State,
        next: &CutCellGeometry,
        fragments: FragmentInput<'_>,
        wall: Walls<'_>,
        step: (f64, PressureSettings),
        cancelled: impl FnMut() -> bool,
    ) -> Result<FragmentProjection<'_>, Error> {
        self.project_fragments(state, Some(next), fragments, wall, None, step, cancelled)
    }

    pub(in crate::voxel_material) fn project_fragment_wall(
        &mut self,
        state: &State,
        fragments: FragmentInput<'_>,
        wall: Walls<'_>,
        dt: f64,
        settings: PressureSettings,
        cancelled: impl FnMut() -> bool,
    ) -> Result<FragmentProjection<'_>, Error> {
        self.project_fragments(
            state,
            None,
            fragments,
            wall,
            None,
            (dt, settings),
            cancelled,
        )
    }

    /// Solve the end pressure together with the velocity of one body.
    /// `walls[body.id]` must equal `body.velocity` on entry.
    pub(in crate::voxel_material) fn project_free_body(
        &mut self,
        state: &State,
        fragments: FragmentInput<'_>,
        wall: Walls<'_>,
        body: &mut FreeWall,
        step: (f64, PressureSettings),
        cancelled: impl FnMut() -> bool,
    ) -> Result<FragmentProjection<'_>, Error> {
        self.project_fragments(state, None, fragments, wall, Some(body), step, cancelled)
    }

    #[expect(clippy::too_many_arguments)]
    fn project_fragments(
        &mut self,
        state: &State,
        target: Option<&CutCellGeometry>,
        data: FragmentInput<'_>,
        wall: Walls<'_>,
        mut body: Option<&mut FreeWall>,
        (dt, settings): (f64, PressureSettings),
        mut cancel: impl FnMut() -> bool,
    ) -> Result<FragmentProjection<'_>, Error> {
        self.check_workspace(state, &mut cancel)?;
        crate::pressure::validate_pressure_settings(dt, settings)?;
        state.open.validate(state.periodic.0)?;
        let old = wall.validate(state)?;
        let next = target.unwrap_or(old);
        if next.geometry() != &self.grid
            || next.spanning_axis() != old.spanning_axis()
            || next.body_count() != old.body_count()
        {
            return Err(Error::GeometryMismatch);
        }
        if matches!(self.pressure, PressureSolver::Channel(_))
            || (!data.old.cells().is_empty() && !self.pressure.supports_elimination())
        {
            return Err(Error::UnsupportedCutCellPhysics);
        }
        let endpoint = target.is_none();
        if body.is_some() && (!endpoint || !self.pressure.supports_elimination()) {
            return Err(Error::UnsupportedCutCellPhysics);
        }
        // Separate pockets accelerate the body even before the shared
        // solve. Move that part into the prescribed wall velocity first.
        let mut moved =
            [crate::voxel_material::RigidWallVelocity::STATIONARY; crate::cut_cell::MAX_CUT_BODIES];
        let mut finish = moved;
        let wall = if let Some(body) = body.as_deref_mut() {
            let slots = &mut moved[..wall.0.len()];
            slots.copy_from_slice(wall.0);
            if !data.old.cells().is_empty() {
                let change = pocket_response(state, old, data, wall, body, dt, &mut cancel)?;
                body.advance(&change)?;
            }
            slots[body.id] = body.velocity;
            Walls(slots)
        } else {
            wall
        };
        let physical_ends = endpoint && !data.homogeneous;
        let sweep = Sweep {
            state,
            old,
            next,
            wall,
            dt,
            physical_ends,
            fragments: Some(data),
            apertures: if endpoint {
                None
            } else {
                Openings::new(
                    old,
                    next,
                    wall,
                    dt,
                    data.scratch_limit,
                    !data.old.cells().is_empty(),
                    &mut cancel,
                )?
            },
        };
        let base = PressureOperator::new(&self.grid, 1.)?
            .with_periodic_axes(state.periodic)?
            .with_solid(state.solid())
            .with_open_faces(open_boundary(state, !physical_ends));
        if data.moving_frame {
            if endpoint {
                return Err(Error::GeometryMismatch);
            }
        } else {
            base.validate_velocity_f64(state.velocity.each_ref().map(Vec::as_slice))?;
        }
        data.check(old, next)?;
        // Mesh construction has already released the triangle scratch.
        // Retained face runs remain live until the last pressure correction.
        let retained = match &sweep.apertures {
            Some(Openings::Mesh(mesh)) => mesh.allocated_bytes(),
            _ => 0,
        };
        let mut budget = Budget {
            limit: data.scratch_limit,
            used: retained,
        };
        let mut patches = budget.array::<FragmentFlow>(data.velocity_m_s.len())?;
        let mut pressure = budget.array::<Parts>(data.fractions.len())?;
        let allocated_bytes = budget.used - retained;
        let mut graph = Graph::new(data, &sweep, endpoint, &mut budget, &mut cancel)?;
        let rates = &mut self.velocity;
        let weights = &mut self.face_density;
        sweep.fill_faces(rates, weights, None, &mut cancel)?;
        graph.predict(rates, weights)?;
        let geometry_residual_m3 = sweep.assemble_rhs(rates, &mut self.rhs, &mut cancel)?;
        if endpoint {
            // Integrate the actual wall patch. Subtracting nearly full
            // blocked-face rates can lose the displacement of a wet sliver.
            wall.add_displacement(
                state,
                &mut self.rhs,
                WallTerm::PressureRhs { dt },
                &mut cancel,
            )?;
        }
        if endpoint
            && state.open.is_empty()
            && matches!(
                crate::pressure::check_rhs_compatibility(&base, &self.rhs),
                Err(PressureError::IncompatibleRhs { .. })
            )
        {
            // A nearly solenoidal sealed predictor can need shared
            // rounding for the total (fluid and solid) face rates. Repeat
            // with shared rates and retain the physical wall check below.
            wall.blocked_flux(old, weights, &mut cancel)?;
            for (fluid, solid) in rates.iter_mut().zip(weights.iter()) {
                for (q, b) in fluid.iter_mut().zip(solid) {
                    *q = checked(*q + b)?;
                }
            }
            sweep.assemble_rhs(rates, &mut self.rhs, &mut cancel)?;
            sweep.fill_faces(rates, weights, None, &mut cancel)?;
            graph.predict(rates, weights)?;
        }
        // Eliminate only the local pressure jumps. The rectangular graph
        // and all existing PCG and multigrid workspaces remain in use.
        let columns = match body.as_deref() {
            Some(body) => Some(PartColumns::new(
                data,
                &graph.rows,
                body.id,
                body.velocity.pivot_m,
                &mut budget,
            )?),
            None => None,
        };
        let mut elimination = Elimination::new(&mut graph, dt, &mut budget, &mut cancel)?;
        elimination.reduce(&mut self.rhs)?;
        let local = match &columns {
            Some(columns) => elimination.body_columns(columns, &mut budget)?,
            None => Vec::new(),
        };
        let coupling = match body.as_deref() {
            Some(body) => Some(Coupling::new(
                old,
                (!pressure.is_empty()).then_some(&elimination),
                &local,
                body,
                &mut budget,
            )?),
            None => None,
        };
        let mut op = base.prepare_swept_box(
            next,
            weights.each_ref().map(Vec::as_slice),
            &mut self.divergence,
        )?;
        if let Some(coupling) = &coupling {
            op = op.with_elimination(coupling)?;
        } else if !pressure.is_empty() {
            op = op.with_elimination(&elimination)?;
        }
        if physical_ends {
            op.pressure_faces(|row, w, p| {
                self.rhs[row] += w * p;
                if !self.rhs[row].is_finite() {
                    return Err(OperatorError::ArithmeticFailure);
                }
                Ok(())
            })?;
        }
        let mut result = self.pressure.solve_rhs(
            &op,
            state,
            &self.rhs,
            dt,
            settings.with_margin(),
            &mut cancel,
        );
        if let Err(Error::Pressure(PressureError::IncompatibleRhs {
            sum,
            rounding_budget,
        })) = result
            && !endpoint
            && op.has_gauge()
        {
            sweep.close_roundoff(
                &mut self.rhs,
                geometry_residual_m3,
                sum,
                rounding_budget,
                &mut cancel,
            )?;
            result = self.pressure.solve_rhs(
                &op,
                state,
                &self.rhs,
                dt,
                settings.with_margin(),
                &mut cancel,
            );
        }
        let report = result.map_err(projection_error)?;
        let solved = self.pressure.pressure();
        let change = match &coupling {
            Some(coupling) => coupling.response(solved, dt)?,
            None => [0.; 6],
        };
        drop(coupling);
        if let Some(body) = body.as_deref_mut() {
            let before = body.motion();
            body.advance(&change)?;
            let change = difference(body.motion(), before);
            elimination.shift(&local, &change, dt)?;
            finish[..wall.0.len()].copy_from_slice(wall.0);
            finish[body.id] = body.velocity;
        }
        elimination.recover(solved, &mut pressure)?;
        let wall = if let (Some(body), Some(columns)) = (body, &columns) {
            columns.add_source(&mut graph.rows, &change)?;
            body.measure(old, &graph.rows, columns, solved, &pressure)?;
            Walls(&finish[..wall.0.len()])
        } else {
            wall
        };
        let velocity = weights;
        sweep.fill_faces(rates, velocity, Some(solved), &mut cancel)?;
        let views = Views {
            rates,
            velocity,
            solution: solved,
            parts: &pressure,
            patches: &mut patches,
        };
        let local = graph.correct(&sweep, views, &mut cancel)?;
        let aggregate = if endpoint {
            // Sum rates before division by a possibly tiny wet volume.
            fill(&mut self.divergence, &mut cancel, |i| {
                sweep.imbalance(i, rates)
            })?;
            wall.add_displacement(
                state,
                &mut self.divergence,
                WallTerm::FluxBalance,
                &mut cancel,
            )?;
            let mut peak = 0f64;
            for (i, (&q, &volume)) in self.divergence.iter().zip(old.fluid_volumes()).enumerate() {
                if volume > 0. {
                    let volume = volume * state.size(coordinate(&self.grid, i));
                    peak = peak.max(divide(q.abs(), volume)?);
                } else if q != 0. {
                    return Err(Error::GeometryMismatch);
                }
            }
            peak
        } else {
            sweep.verify(rates, &mut cancel)?
        };
        let actual = local.max(aggregate);
        if actual > settings.divergence_limit {
            return Err(Error::Divergence {
                actual,
                limit: settings.divergence_limit,
            });
        }
        // The Krylov unknown is a conductance-weighted potential. Display
        // a wet-volume mean instead. Retain the physical pressures for
        // impulse work and all transport decisions.
        self.rhs.copy_from_slice(solved);
        for ((a, b), p) in data
            .old
            .cells()
            .iter()
            .zip(data.next.cells())
            .zip(&pressure)
        {
            let volume = if b.volume_m3 == [0.; MAX_PARTS] {
                a.volume_m3
            } else {
                b.volume_m3
            };
            let total = sum(volume.into_iter())?;
            self.rhs[a.cell] = if total > 0. {
                let weighted = crate::voxel_material::sum_checked(
                    volume.into_iter().zip(p).map(|(v, &x)| multiply(v, x)),
                )?;
                divide(weighted, total)?
            } else {
                0.
            };
        }
        if cancel() {
            return Err(Error::Cancelled);
        }
        state.unscale(velocity);
        Ok(FragmentProjection {
            base: SweepProjection {
                rates,
                velocity,
                pressure: &self.rhs,
                report: ProjectionReport {
                    pressure: report,
                    actual_divergence_max: actual,
                },
                geometry_residual_m3,
            },
            patches,
            pressure,
            allocated_bytes,
        })
    }
}

/// Velocity change caused by the pockets at a zero shared pressure.
fn pocket_response(
    state: &State,
    cut: &CutCellGeometry,
    data: FragmentInput<'_>,
    wall: Walls<'_>,
    body: &FreeWall,
    dt: f64,
    cancel: &mut impl FnMut() -> bool,
) -> Result<coupling::Motion, Error> {
    let sweep = Sweep {
        state,
        old: cut,
        next: cut,
        wall,
        dt,
        physical_ends: true,
        fragments: Some(data),
        apertures: None,
    };
    let mut budget = Budget {
        limit: data.scratch_limit,
        used: 0,
    };
    let mut graph = Graph::new(data, &sweep, true, &mut budget, cancel)?;
    let pivot = body.velocity.pivot_m;
    let columns = PartColumns::new(data, &graph.rows, body.id, pivot, &mut budget)?;
    let elimination = Elimination::new(&mut graph, dt, &mut budget, cancel)?;
    let local = elimination.body_columns(&columns, &mut budget)?;
    Coupling::new(cut, Some(&elimination), &local, body, &mut budget)?.local_response(
        &local,
        elimination.sources(),
        dt,
    )
}

struct Views<'a> {
    rates: &'a mut [Vec<f64>; 3],
    velocity: &'a mut [Vec<f64>; 3],
    solution: &'a [f64],
    parts: &'a [Parts],
    patches: &'a mut [FragmentFlow],
}
