//! Aperture moments for fixed subfaces and internal Cartesian links.
//!
//! Extend the rectangle along its positive normal to the exterior. Each
//! signed wall projection in this column contributes to the difference
//! between the open areas on the two ends. Tangential coordinates and
//! time are invariant along the column, so the identity holds for their
//! first moments too. The exterior end is entirely open. Sum individual
//! clipped triangles before subtracting, including reentrant surfaces.
mod column;
mod phase;
mod portion;

use super::{
    BodyMotion, Bounds, Cover, CutCellGeometry, Domain, Error, Failure, Invalid, MAX_VISITS,
    Moment, Motion, Point, ROUND, Result, Sum, SweptAperture, Triangle, Work, motion::harmonic,
    runs::aperture,
};
use crate::cut_cell::{MAX_CUT_BODIES, fragments::Patch};
use column::Column;
use std::array;

type Output<T> = std::result::Result<T, Error>;

/// The interval, including all bodies and rectangle queries, shares one
/// visit budget. Store one path per body and borrow the mesh BVHs.
pub(crate) struct PatchSweep<'a> {
    poses: [&'a CutCellGeometry; 2],
    bodies: [Option<Body>; MAX_CUT_BODIES],
    remaining: usize,
}

struct Body {
    path: Motion,
    pad: Point,
    reverse: bool,
}

impl<'a> PatchSweep<'a> {
    #[cfg(test)]
    pub(crate) fn new(
        old: &'a CutCellGeometry,
        next: &'a CutCellGeometry,
        motion: BodyMotion,
        cancelled: impl FnMut() -> bool,
    ) -> Output<Self> {
        Self::from_bodies(old, next, &[motion], cancelled)
    }

    /// Motions follow constructor order, including stationary bodies.
    /// Validate both endpoint meshes and the same swept separation as
    /// the whole-face rasterizer before evaluating any aperture.
    pub(crate) fn from_bodies(
        old: &'a CutCellGeometry,
        next: &'a CutCellGeometry,
        motions: &[BodyMotion],
        mut cancelled: impl FnMut() -> bool,
    ) -> Output<Self> {
        let mut work = Work {
            remaining: MAX_VISITS,
            cancelled: &mut cancelled,
        };
        work.poll()?;
        if motions.len() > MAX_CUT_BODIES {
            return Err(Error::MovingGeometry(Invalid::RasterizationLimit));
        }
        if old.body_count() != motions.len() || next.body_count() != motions.len() {
            return Err(Error::MovingGeometry(Invalid::InvalidShell));
        }
        let mut sweep = Self {
            poses: [old, next],
            bodies: [const { None }; MAX_CUT_BODIES],
            remaining: 0,
        };
        for (owner, &motion) in motions.iter().enumerate() {
            let path = Motion::new(old, next, owner, motion, &mut work)?;
            for other in sweep.bodies[..owner].iter().flatten() {
                if !other.path.bounds.separate(path.bounds) {
                    // The caller bounds the memory of the same cells when it
                    // sweeps whole faces.
                    let find = |path: &Motion| path.touched(old, usize::MAX);
                    Cover::certify::<Failure>(
                        [
                            &mut path.cover(old, next)?,
                            &mut other.path.cover(old, next)?,
                        ],
                        [&|| find(&path), &|| find(&other.path)],
                    )?;
                }
            }
            let reverse = path.reverse_winding(old, &mut work)?;
            let mut pad = [0.; 3];
            portion::visit(sweep.poses, owner, &path, |part| {
                part.extend(&mut pad, &mut work)
            })?;
            sweep.bodies[owner] = Some(Body { path, pad, reverse });
        }
        work.poll()?;
        sweep.remaining = work.remaining;
        Ok(sweep)
    }

    /// Visits left in the budget of this interval.
    pub(crate) fn remaining(&self) -> usize {
        self.remaining
    }

    /// A fixed plane at `p[axis]+at` in lattice coordinates. Tangential
    /// bounds lo and hi are local to p and lie in [0,1]. Use MAC indices
    /// and at=0 for a grid face, or a cell index and its divider offset.
    /// Empty overlaps have zero area and a conventional midpoint.
    #[cfg(test)]
    pub(crate) fn patch(
        &mut self,
        patch: Patch,
        mut cancelled: impl FnMut() -> bool,
    ) -> Output<SweptAperture> {
        let mut work = Work {
            remaining: self.remaining,
            cancelled: &mut cancelled,
        };
        let result = self.integrate(patch, &mut work);
        self.remaining = work.remaining;
        Ok(result?)
    }

    /// Evaluate several patches at once. Each may use the whole remaining
    /// allowance. Charge them in order, so that the limit is reached at the
    /// same patch as with one call after another. A window without a patch
    /// gives no opening.
    pub(crate) fn patches(
        &mut self,
        patches: std::ops::Range<usize>,
        window: impl Fn(usize) -> std::result::Result<Option<Patch>, Invalid> + Sync,
        mut cancelled: impl FnMut() -> bool,
    ) -> Output<Vec<Output<Option<SweptAperture>>>> {
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let (first, start) = (patches.start, self.remaining);
        let this = &*self;
        let found = crate::parallel::map_costly(patches.len(), |i| {
            let mut never = || false;
            let mut work = Work {
                remaining: start,
                cancelled: &mut never,
            };
            let result = window(first + i).map_err(Failure::from).and_then(|patch| {
                patch
                    .map(|patch| this.integrate(patch, &mut work))
                    .transpose()
            });
            (result, start - work.remaining)
        });
        if cancelled() {
            return Err(Error::Cancelled);
        }
        Ok(found
            .into_iter()
            .map(|(result, used)| {
                let left = self.remaining.checked_sub(used);
                self.remaining = left.unwrap_or(0);
                left.ok_or(Invalid::RasterizationLimit)
                    .map_err(Failure::from)?;
                Ok(result?)
            })
            .collect())
    }

    fn visit(
        &self,
        column: &Column,
        work: &mut Work<'_>,
        mut emit: impl FnMut(portion::Portion<'_>, &Body, &mut Work<'_>) -> Result<()>,
    ) -> Result<()> {
        if column.intersects_grid() {
            let count = self.poses[0].body_count();
            for (owner, slot) in self.bodies[..count].iter().enumerate() {
                let body = slot.as_ref().ok_or(Invalid::InvalidShell)?;
                // A closed shell entirely beyond this rectangle has zero
                // signed projection over the column. Avoid cancellation
                // across distant members of the same Cartesian line.
                if count > 1 && !column.touches(body.path.bounds) {
                    continue;
                }
                portion::visit(self.poses, owner, &body.path, |part| emit(part, body, work))?;
            }
        }
        work.poll()
    }

    fn integrate(&self, patch: Patch, work: &mut Work<'_>) -> Result<SweptAperture> {
        work.poll()?;
        work.visit()?;
        let grid = self.poses[0].geometry();
        let column = Column::new(grid, patch)?;
        let mut wall = [Sum::default(); 4];
        self.visit(&column, work, |part, body, work| {
            part.add(&column, body, &mut wall, work)
        })?;
        column.opening(grid, wall.map(Sum::value))
    }
}

#[cfg(test)]
mod tests;
