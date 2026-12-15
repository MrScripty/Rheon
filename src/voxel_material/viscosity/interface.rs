//! A disjoint pair of viscous updates on a 2:1 block. Keep one half
//! mass on either side of every velocity on an artificial plane.
mod shear;

use super::{
    Axis, Dof, MaterialViscosityWorkspace as Workspace, ViscosityReport,
    VoxelMaterialError as Error, VoxelMaterialState as State, checked, divide, face_mass, multiply,
    upper,
};
use crate::voxel_material::{WallBlock, sum};

/// Viscous energy and impulse over the exterior parent and entire child.
/// Measurements precede pressure projection and exclude advection.
#[derive(Debug, Clone, Copy)]
pub struct InterfaceViscosity {
    /// Kinetic energy of the active dual masses before diffusion.
    pub kinetic_before_j: f64,
    /// Kinetic energy of those same masses after diffusion.
    pub kinetic_after_j: f64,
    /// Total dissipation from bulk strain and boundary friction.
    pub dissipation_w: f64,
    /// Part of dissipation_w from mixed strains spanning the interface.
    pub shear_dissipation_w: f64,
    /// Work of all prescribed velocities, including normal_trace_work_j.
    pub prescribed_work_j: f64,
    /// Work of the normal constraint, including prescribed fine offsets
    /// when held fixed. Should vanish to roundoff with free offsets and
    /// matching mean velocities.
    pub normal_trace_work_j: f64,
    /// Absolute mismatch between stress work and dissipation.
    pub work_error_w: f64,
    /// Floating-point allowance for the stress work identity.
    pub work_budget_w: f64,
    /// Error in the explicit kinetic energy update including its quadratic term.
    pub identity_error_j: f64,
    /// Floating-point allowance for the energy check.
    pub arithmetic_budget_j: f64,
    /// Bound on the largest mass-normalized strain eigenvalue.
    pub spectral_bound_s_inv: f64,
    /// Viscous impulse delivered to fine fluid by the exterior, in XYZ.
    pub impulse_into_fine_ns: [f64; 3],
}

#[derive(Clone, Copy, Default)]
pub(in crate::voxel_material) enum Region {
    #[default]
    Whole,
    Exterior(WallBlock, bool),
    Child(bool),
}

impl Region {
    pub(super) fn covered(self, p: [usize; 3]) -> bool {
        matches!(self, Self::Exterior(block, _) if block.contains(p))
    }

    // The active parent unknowns outside the block retain their usual
    // masses. Each boundary of the block contributes just its adjacent
    // half cell. A full axis has no artificial normal at either end.
    pub(in crate::voxel_material) fn mass(
        self,
        state: &State,
        axis: Axis,
        p: [usize; 3],
    ) -> Result<f64, Error> {
        self.measure::<false>(state, axis, p)
    }

    // In a strain bound each occurrence of the constrained normal
    // multiplies the same increment. Normalize it by the combined mass
    // whenever forming the operator, then merge all five bounds below.
    pub(super) fn bound_mass(self, state: &State, axis: Axis, p: [usize; 3]) -> Result<f64, Error> {
        // For free offsets the force projection is contractive in the
        // half-mass norm. Bound the unconstrained operator in that norm.
        match self {
            Self::Child(true) | Self::Exterior(_, true) => self.mass(state, axis, p),
            _ => self.measure::<true>(state, axis, p),
        }
    }

    fn measure<const COMBINED: bool>(
        self,
        state: &State,
        axis: Axis,
        p: [usize; 3],
    ) -> Result<f64, Error> {
        let d = axis.index();
        match self {
            Self::Child(_) => {
                if let Some(phase) = state.interface_phase[d]
                    && (p[d] == 0 || p[d] == state.grid.counts()[d])
                {
                    return multiply(
                        (if COMBINED { 6. } else { 0.5 }) * state.grid.cell_volume(),
                        state.materials.density(phase),
                    );
                }
            }
            Self::Exterior(block, _) => {
                let low = block.lower();
                let high = block.upper();
                if (0..3).all(|b| b == d || (low[b]..high[b]).contains(&p[b]))
                    && (low[d]..=high[d]).contains(&p[d])
                {
                    if low[d] == 0 || (p[d] != low[d] && p[d] != high[d]) {
                        return Ok(0.);
                    }
                    return multiply(
                        if COMBINED { 0.75 } else { 0.5 },
                        face_mass(state, state.liquid_fraction(), axis, p)?,
                    );
                }
            }
            _ => {}
        }
        face_mass(state, state.liquid_fraction(), axis, p)
    }

    pub(super) fn sample(
        self,
        state: &State,
        d: usize,
        mut p: [usize; 3],
        coefficient: f64,
    ) -> Result<Dof, Error> {
        p[d] = state
            .periodic
            .canonical_face(d, p[d], state.grid.counts()[d]);
        let axis = Axis::ALL[d];
        Ok(Dof {
            axis: d,
            index: state.grid.face_unchecked(axis, p),
            coefficient,
            mass: self.bound_mass(state, axis, p)?,
        })
    }
}

struct Level<'a> {
    state: &'a mut State,
    stress: &'a mut Workspace,
    region: Region,
}

impl Level<'_> {
    // Route work across the partition without adding a second strain.
    // Include its absolute expression scale even when the net power is tiny.
    fn exchange_power(&mut self, power: f64, scale: f64) -> Result<(), Error> {
        let w = &mut self.stress;
        w.prescribed_power = checked(w.prescribed_power + power)?;
        w.strain_work_scale = upper(w.strain_work_scale + scale)?;
        Ok(())
    }
}

/// Independent choices for the normal updates and the shear quadrature.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::voxel_material) struct InterfaceStrain {
    pub free_offsets: bool,
    pub cubic: bool,
}

struct Pair<'a> {
    cubic: bool,
    coarse: Level<'a>,
    fine: Level<'a>,
    block: WallBlock,
    shear: f64,
    trace_power: f64,
    boundary_power: f64,
    force: [f64; 3],
}

impl Pair<'_> {
    // Both sides use the same mean acceleration. This is an orthogonal
    // projection of the unconstrained accelerations in the mass norm.
    // It cannot increase the explicit stability bound. Fixed offsets
    // within a tile can do work, so account for them at the actual speeds.
    fn normals(&mut self, cancelled: &mut impl FnMut() -> bool) -> Result<(), Error> {
        let mut count = 0usize;
        self.block.visit(|axis, p, children| {
            if count.is_multiple_of(256) && cancelled() {
                return Err(Error::Cancelled);
            }
            count += 1;
            let d = axis.index();
            let i = self.coarse.state.grid.face_unchecked(axis, p);
            let ids = children.map(|q| self.fine.state.grid.face_unchecked(axis, q));
            let free = matches!(self.fine.region, Region::Child(true));
            if !free {
                // With fixed offsets all five coefficients share one
                // mass-normalized velocity. Merge these bounds only.
                let mut bound = self.coarse.stress.row_bound[d][i];
                for j in ids {
                    bound = upper(bound + self.fine.stress.row_bound[d][j])?;
                }
                self.coarse.stress.row_bound[d][i] = bound;
                for j in ids {
                    self.fine.stress.row_bound[d][j] = bound;
                }
            }
            let coarse = self.coarse.stress.ku[d][i];
            let fine = ids.map(|j| self.fine.stress.ku[d][j]);
            // Coarse and fine half masses have ratio 8:1. ku is the
            // negative of the physical force. A positive fine reduction
            // is a gain of momentum by the fine fluid.
            let share = divide(sum(std::iter::once(coarse).chain(fine))?, 12.)?;
            let outer = multiply(8., share)?;
            let change = checked(coarse - outer)?;
            let u = self.coarse.state.velocity[d][i];
            self.coarse.stress.ku[d][i] = outer;
            let power = multiply(change, u)?;
            self.coarse
                .exchange_power(power, upper(power.abs() + multiply(outer, u)?.abs())?)?;
            let mut inner = 0.;
            let mut scale = 0.;
            let mut trace = 0.;
            for (j, old) in ids.into_iter().zip(fine) {
                let speed = self.fine.state.velocity[d][j];
                // A free tile imposes only mean continuity. Each fine
                // force gets one quarter of the opposing correction,
                // retaining its original difference from the mean.
                let next = if free {
                    checked(old + multiply(0.25, change)?)?
                } else {
                    share
                };
                let delta = checked(old - next)?;
                self.fine.stress.ku[d][j] = next;
                self.force[d] = checked(self.force[d] + delta)?;
                let work = multiply(delta, speed)?;
                inner = checked(inner + work)?;
                scale = upper(scale + work.abs() + multiply(next, speed)?.abs())?;
                trace = checked(trace + multiply(delta, checked(speed - u)?)?)?;
            }
            self.fine.exchange_power(inner, scale)?;
            self.trace_power = checked(self.trace_power + trace)?;
            Ok(())
        })
    }

    fn advance(
        mut self,
        dt: f64,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<(ViscosityReport, ViscosityReport, InterfaceViscosity), Error> {
        if !dt.is_finite() || dt <= 0. {
            return Err(Error::InvalidTimeStep);
        }
        for level in [&mut self.coarse, &mut self.fine] {
            level
                .stress
                .assemble_region(level.state, level.region, &mut cancelled)?;
        }
        self.boundary_power =
            checked(self.coarse.stress.prescribed_power + self.fine.stress.prescribed_power)?;
        self.mixed(&mut cancelled)?;
        self.normals(&mut cancelled)?;
        let bound = self
            .coarse
            .stress
            .spectral_bound()
            .max(self.fine.stress.spectral_bound());
        let (c, ec, wc) = self.coarse.stress.advance_viscosity(
            self.coarse.state,
            dt,
            bound,
            self.coarse.region,
            &mut cancelled,
        )?;
        let (f, ef, wf) = self.fine.stress.advance_viscosity(
            self.fine.state,
            dt,
            bound,
            self.fine.region,
            &mut cancelled,
        )?;
        let before = checked(c.kinetic_before + f.kinetic_before)?;
        let after = checked(c.kinetic_after + f.kinetic_after)?;
        let dissipation = checked(c.dissipation + f.dissipation)?;
        // Audit the physical prescribed terms directly. The individual
        // reports also include the power exchanged between regions.
        let prescribed = checked(self.boundary_power + self.trace_power)?;
        let work_error = checked(checked(wc + wf)? + prescribed - dissipation)?.abs();
        let work_budget = upper(c.work_budget + f.work_budget)?;
        if work_error > work_budget {
            return Err(Error::Balance {
                stage: "nested strain work",
                actual: work_error,
                budget: work_budget,
            });
        }
        let work = multiply(dt, prescribed)?;
        let adjusted = checked(checked(after - before)? - work)?;
        let identity =
            checked(checked(adjusted + multiply(dt, dissipation)?)? - checked(ec + ef)?)?.abs();
        let budget = upper(c.arithmetic_budget + f.arithmetic_budget)?;
        if identity > budget || adjusted > budget {
            return Err(Error::Balance {
                stage: "nested viscous energy",
                actual: identity.max(adjusted),
                budget,
            });
        }
        let mut impulse = self.force;
        for value in &mut impulse {
            *value = multiply(*value, dt)?;
        }
        Ok((
            c,
            f,
            InterfaceViscosity {
                kinetic_before_j: before,
                kinetic_after_j: after,
                dissipation_w: dissipation,
                shear_dissipation_w: self.shear,
                prescribed_work_j: work,
                normal_trace_work_j: multiply(dt, self.trace_power)?,
                work_error_w: work_error,
                work_budget_w: work_budget,
                identity_error_j: identity,
                arithmetic_budget_j: budget,
                spectral_bound_s_inv: bound,
                impulse_into_fine_ns: impulse,
            },
        ))
    }
}

impl Workspace {
    pub(in crate::voxel_material) fn apply_pair(
        &mut self,
        coarse: &mut State,
        (inner, fine): (&mut Workspace, &mut State),
        block: WallBlock,
        InterfaceStrain {
            free_offsets,
            cubic,
        }: InterfaceStrain,
        dt: f64,
        cancelled: impl FnMut() -> bool,
    ) -> Result<(ViscosityReport, ViscosityReport, InterfaceViscosity), Error> {
        Pair {
            cubic,
            coarse: Level {
                state: coarse,
                stress: self,
                region: Region::Exterior(block, free_offsets),
            },
            fine: Level {
                state: fine,
                stress: inner,
                region: Region::Child(free_offsets),
            },
            block,
            shear: 0.,
            trace_power: 0.,
            boundary_power: 0.,
            force: [0.; 3],
        }
        .advance(dt, cancelled)
    }
}
