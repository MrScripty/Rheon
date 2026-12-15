//! Matched pressure mass on the single periodic slab. In paired coordinates
//! M = D - L. D is the full-span diagonal and L a weighted graph Laplacian.
//! Each pass projects with D, moving L times the last projected increment
//! to the right-hand side. The added impulses sum to zero per component.
use super::super::{Axis, Error, Simulation, Stage, State, WallBlock, checked, multiply};
use crate::voxel_material::transport::MatchedScratch;

/// Conservative part of the pressure update on the exterior coarse grid.
/// Each neighbouring pair exchanges pressure impulse. The target uses the
/// final pressure increment, the applied exchange uses the previous pass.
#[derive(Clone, Copy, Debug, Default)]
pub struct MatchedPressure {
    /// Work of the applied exchange on stored velocities in J.
    pub stored_work_j: f64,
    /// Work of the same exchange on paired velocities in J.
    pub paired_work_j: f64,
    /// Work of the target exchange on paired velocities in J.
    pub target_work_j: f64,
    /// Largest remaining change in the redistribution in m/s.
    pub residual_max_m_s: f64,
    /// Net applied impulse over all exterior faces in world XYZ N·s.
    pub impulse_ns: [f64; 3],
}

// At either slab end the X-like mean velocity has only 3/4 of a
// coarse face mass. Each pair carries the same weight at its two ends.
// A missing neighbour repeats the centre and contributes exactly zero.
#[derive(Clone, Copy)]
pub(in super::super) struct Face {
    pub axis: usize,
    pub index: usize,
    across: [usize; 2],
    along: Option<[usize; 2]>,
    mass: f64,
}

impl Face {
    pub fn forward(
        self,
        mut edge: impl FnMut(usize, f64) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let weight = if self.along.is_some() {
            1. / 16.
        } else {
            1. / 8.
        };
        if self.across[1] != self.index {
            edge(self.across[1], weight)?;
        }
        if let Some([_, hi]) = self.along {
            edge(hi, weight)?;
        }
        Ok(())
    }

    fn increment(self, end: &[f64], start: &[f64], direct: &[f64]) -> Result<f64, Error> {
        // Normal pressure feedback is part of the increment. Tangential
        // feedback is T times the change in the subface deviations and
        // must be removed before applying the paired mass.
        let delta =
            |i: usize| end[i] - start[i] - if self.along.is_some() { direct[i] } else { 0. };
        let u = delta(self.index);
        let difference = |[lo, hi]: [usize; 2]| (u - delta(lo)) + (u - delta(hi));
        let change = if let Some(row) = self.along {
            (difference(self.across) + difference(row)) / 16.
        } else {
            difference(self.across) / 8.
        };
        checked(change / self.mass)
    }
}

// Walk the exterior from the high slab end through the seam to the low
// end. Tangential components own one link per coarse cell. The normal
// component owns one additional link at the low end.
pub(in super::super) fn visit(
    state: &State,
    block: WallBlock,
    stage: Stage,
    cancel: &mut impl FnMut(Stage) -> bool,
    mut face: impl FnMut(Face) -> Result<(), Error>,
) -> Result<(), Error> {
    let d = block
        .low
        .iter()
        .position(|&i| i != 0)
        .ok_or(Error::UnsupportedPeriodicFlow)?;
    let n = state.grid.counts();
    let len = n[d] - block.high[d] + block.low[d];
    for axis in Axis::ALL {
        let a = axis.index();
        let normal = a == d;
        let last = len - usize::from(!normal);
        let mut shape = n;
        shape[d] = last + 1;
        for z in 0..shape[2] {
            if cancel(stage) {
                return Err(Error::Cancelled);
            }
            for y in 0..shape[1] {
                for x in 0..shape[0] {
                    let mut p = [x, y, z];
                    let i = p[d];
                    p[d] = (block.high[d] + i) % n[d];
                    let index = state.grid.face_unchecked(axis, p);
                    let neighbour = |dim: usize, next: bool| {
                        let mut q = p;
                        q[dim] = if next {
                            state.periodic.next(dim, p[dim], n[dim])
                        } else {
                            state.periodic.previous(dim, p[dim], n[dim])
                        };
                        state.grid.face_unchecked(axis, q)
                    };
                    let across = [
                        if i == 0 { index } else { neighbour(d, false) },
                        if i == last { index } else { neighbour(d, true) },
                    ];
                    let along = (!normal).then(|| [neighbour(a, false), neighbour(a, true)]);
                    let mass = if normal && (i == 0 || i == last) {
                        0.75
                    } else {
                        1.
                    };
                    face(Face {
                        axis: a,
                        index,
                        across,
                        along,
                        mass,
                    })?;
                }
            }
        }
    }
    Ok(())
}

pub(in super::super) fn prepare(parent: &mut Simulation) -> Result<(), Error> {
    let work = parent.transport.matched_scratch()?;
    for d in 0..3 {
        work.start[d].copy_from_slice(&parent.candidate.velocity[d]);
        work.direct[d].fill(0.);
    }
    Ok(())
}

pub(in super::super) fn update(
    state: &State,
    block: WallBlock,
    work: MatchedScratch<'_>,
    projected: [&[f64]; 3],
    cancel: &mut impl FnMut(Stage) -> bool,
) -> Result<(), Error> {
    visit(state, block, Stage::Projection, cancel, |f| {
        let d = f.axis;
        work.redistribution[d][f.index] =
            f.increment(projected[d], &work.start[d], &work.direct[d])?;
        Ok(())
    })
}

pub(in super::super) fn apply(
    parent: &mut Simulation,
    block: WallBlock,
    cancel: &mut impl FnMut(Stage) -> bool,
) -> Result<f64, Error> {
    let work = parent.transport.matched_scratch()?;
    let velocity = &mut parent.candidate.velocity;
    let mut peak = 0_f64;
    visit(&parent.state, block, Stage::Projection, cancel, |f| {
        let (d, i) = (f.axis, f.index);
        let base = checked(work.start[d][i] + work.direct[d][i])?;
        let next = checked(base + work.redistribution[d][i])?;
        peak = peak.max(checked(next - velocity[d][i])?.abs());
        work.redistribution[d][i] = checked(next - base)?;
        velocity[d][i] = next;
        Ok(())
    })?;
    for axis in Axis::ALL {
        parent
            .state
            .periodic
            .copy_seam(&parent.state.grid, axis, &mut velocity[axis.index()]);
    }
    Ok(peak)
}

pub(super) fn audit(
    parent: &mut Simulation,
    fine: &State,
    block: WallBlock,
    cancel: &mut impl FnMut(Stage) -> bool,
) -> Result<MatchedPressure, Error> {
    let outer = &parent.candidate;
    let work = parent.transport.matched_scratch()?;
    // The final interface check has consumed the closed fluxes.
    super::transpose::offsets(
        outer,
        fine,
        block,
        true,
        work.flux,
        Stage::Projection,
        cancel,
    )?;
    let mass = multiply(
        outer.materials.density(outer.liquid_fraction()[0]),
        outer.grid.cell_volume(),
    )?;
    let mut result = MatchedPressure::default();
    visit(outer, block, Stage::Projection, cancel, |f| {
        let (d, i) = (f.axis, f.index);
        let target = f.increment(&outer.velocity[d], &work.start[d], &work.direct[d])?;
        let change = work.redistribution[d][i];
        let velocity = outer.velocity[d][i];
        let paired = checked(velocity - work.flux[d][i])?;
        let impulse = multiply(f.mass * mass, change)?;
        result.impulse_ns[d] = checked(result.impulse_ns[d] + impulse)?;
        result.residual_max_m_s = result.residual_max_m_s.max(checked(target - change)?.abs());
        result.stored_work_j = checked(result.stored_work_j + multiply(impulse, velocity)?)?;
        result.paired_work_j = checked(result.paired_work_j + multiply(impulse, paired)?)?;
        result.target_work_j =
            checked(result.target_work_j + multiply(multiply(f.mass * mass, target)?, paired)?)?;
        Ok(())
    })?;
    Ok(result)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
