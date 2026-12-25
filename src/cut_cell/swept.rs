//! Space-time aperture moments for separated rigid closed shells.
//! At each instant the difference of two parallel open-face integrals is
//! the projected wall integral in the cell between them. This also holds
//! with a tangential coordinate or time as a weight. Integrate the clipped
//! triangle contributions first, then prefix along each Cartesian line.
//! Signed projections preserve the winding of a reentrant shell.
mod events;
mod integrate;
mod motion;
mod patch;
mod raster;
mod runs;
#[cfg(test)]
mod tests;

use super::{
    Axis, Budget, Crossed, CutCellError as Invalid, CutCellGeometry, GridGeometry, OVERHANG, ROUND,
    Scale, Sum,
};
use super::{
    coordinate,
    fragments::SweptAperture,
    sets::{Bounds, Cells, Cover},
};
use crate::voxel_material::VoxelMaterialError as Error;
use crate::voxel_material::ordered::{LoopError, in_order_by};
use motion::{Motion, Triangle};
pub(crate) use patch::PatchSweep;
use runs::Run;
use std::array;

type Point = [f64; 3];
type Cell = [usize; 3];
type Result<T> = std::result::Result<T, Failure>;
// Signed projected area, two transverse first moments about the face
// centre, and first moment about the middle of the interval.
type Moment = [f64; 4];
type Moments = [Moment; 3];

#[derive(Clone, Copy)]
struct Patch {
    cell: [u16; 3],
    owner: u8,
    /// One plus the axis if the patch lies outside of its low end.
    beyond: u8,
    values: Moments,
}

impl Patch {
    fn new(cell: Cell, beyond: Option<Axis>, owner: usize, values: Moments) -> Result<Self> {
        let owner = u8::try_from(owner).map_err(|_| Invalid::CapacityOverflow)?;
        if cell.into_iter().any(|v| u16::try_from(v).is_err()) {
            return Err(Invalid::CapacityOverflow.into());
        }
        Ok(Self {
            cell: cell.map(|x| x as u16),
            owner,
            beyond: beyond.map_or(0, |axis| 1 + axis.index() as u8),
            values,
        })
    }

    /// Whether the patch changes the opening along this axis.
    fn counts_along(&self, d: usize) -> bool {
        self.beyond == 0 || usize::from(self.beyond) == d + 1
    }

    fn coordinates(&self) -> Cell {
        self.cell.map(usize::from)
    }
}

/// Full-step motion of one body about a linearly translating pivot.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct BodyMotion {
    pub pivot_m: Point,
    pub displacement_m: Point,
    pub rotation_rad: Point,
}

/// The selected phase occupies n · (x − t travel) ≤ k for 0 ≤ t ≤ 1,
/// in unit coordinates of the donor. Its normal coordinate at the outlet
/// is `at` (zero or one on a MAC face, the divider on an internal link).
#[derive(Debug, Clone, Copy)]
pub(crate) struct AperturePlane {
    pub n: Point,
    pub k: f64,
    pub travel: Point,
    pub at: f64,
}

impl AperturePlane {
    /// Eliminate the normal coordinate after computing the full material
    /// displacement. In the face plane the inequality becomes
    /// n · x ≤ offset + rate t.
    pub(in crate::cut_cell) fn transverse(
        self,
        axis: Axis,
    ) -> std::result::Result<(Point, f64, f64), Invalid> {
        let mut n = self.n;
        let d = axis.index();
        let rate = motion::dot(n, self.travel);
        let offset = self.k - n[d] * self.at;
        n[d] = 0.;
        if !(0.0..=1.).contains(&self.at)
            || !offset.is_finite()
            || !rate.is_finite()
            || n.iter().any(|v| !v.is_finite())
        {
            return Err(Invalid::InsufficientPrecision);
        }
        Ok((n, offset, rate))
    }

    /// Fraction of a triangle on the nonpositive side, from its three
    /// signed vertex distances. For one selected vertex the intersection
    /// is a similar triangle in affine coordinates. For two, retain thin
    /// strips by adding their union instead of subtracting from one.
    pub(in crate::cut_cell) fn triangle_fraction(mut distances: [f64; 3]) -> f64 {
        distances.sort_unstable_by(f64::total_cmp);
        let [a, b, c] = distances;
        if c <= 0. {
            return 1.;
        }
        if a >= 0. {
            return 0.;
        }
        let u = a / (a - c);
        if b >= 0. {
            u * (a / (a - b))
        } else {
            let v = b / (b - c);
            u + v - u * v
        }
    }
}

#[derive(Debug)]
enum Failure {
    Geometry(Invalid),
    Cancelled,
}

impl From<Invalid> for Failure {
    fn from(error: Invalid) -> Self {
        Self::Geometry(error)
    }
}

impl LoopError for Failure {
    fn cancelled() -> Self {
        Self::Cancelled
    }
    fn allocation_failed() -> Self {
        Invalid::AllocationFailed.into()
    }
}

impl From<Failure> for Error {
    fn from(error: Failure) -> Self {
        match error {
            Failure::Cancelled => Self::Cancelled,
            Failure::Geometry(Invalid::BufferLimit { required, limit }) => {
                Self::BufferLimit { required, limit }
            }
            Failure::Geometry(Invalid::CapacityOverflow) => Self::CapacityOverflow,
            Failure::Geometry(Invalid::AllocationFailed) => Self::AllocationFailed,
            Failure::Geometry(e) => Self::MovingGeometry(e),
        }
    }
}

// The swept rasterizer counts candidate slabs, root isolation, and sample
// evaluations separately from constructing either endpoint cut geometry.
const MAX_VISITS: usize = 32_000_000;
/// Mean opening, as a fraction of a voxel face, that stays closed if the
/// face is closed at both ends of the interval.
pub(crate) const BRIEF: f64 = 1e-6;

/// Grid and outer walls that limit the path of a solid.
#[derive(Clone, Copy)]
struct Domain {
    counts: Cell,
    crossed: Crossed,
}

impl Domain {
    fn new(cut: &CutCellGeometry) -> Self {
        Self {
            counts: cut.geometry().counts(),
            crossed: cut.crossed(),
        }
    }

    /// Whether a path stays inside of every wall that it may not cross.
    fn holds(&self, d: usize, low: f64, high: f64) -> bool {
        let far = OVERHANG as f64;
        let n = self.counts[d] as f64;
        let [a, b] = self.crossed[d];
        low > if a { -far - 1. } else { 0. } && high < n + if b { far + 1. } else { 0. }
    }
}

struct Work<'a> {
    remaining: usize,
    cancelled: &'a mut dyn FnMut() -> bool,
}

impl Work<'_> {
    fn poll(&mut self) -> Result<()> {
        if (self.cancelled)() {
            return Err(Failure::Cancelled);
        }
        Ok(())
    }

    fn visit(&mut self) -> Result<()> {
        self.remaining = self
            .remaining
            .checked_sub(1)
            .ok_or(Invalid::RasterizationLimit)?;
        if self.remaining.is_multiple_of(1024) {
            self.poll()?;
        }
        Ok(())
    }
}

/// Sparse runs of equal face moments along axis lines, valid for one
/// interval. There is no retained per-voxel or per-triangle scratch.
#[derive(Debug)]
pub(crate) struct MeshSweep {
    grid: GridGeometry,
    runs: [Vec<Run>; 3],
    owners: Vec<Cover>,
    transient_blocking: bool,
    peak: usize,
}

impl MeshSweep {
    /// Translation of the pivot in metres and right-handed rotation vector
    /// in radians over the entire step. The caller retains both endpoint
    /// cuts. The byte limit covers all additional heap payloads.
    pub(crate) fn new(
        old: &CutCellGeometry,
        next: &CutCellGeometry,
        pivot_m: Point,
        displacement_m: Point,
        rotation_rad: Point,
        limit: usize,
        cancelled: impl FnMut() -> bool,
    ) -> std::result::Result<Self, Error> {
        Self::from_bodies(
            old,
            next,
            &[BodyMotion {
                pivot_m,
                displacement_m,
                rotation_rad,
            }],
            limit,
            cancelled,
        )
    }

    /// Motions and poses use the same constructor order. Reject any pair
    /// whose swept bounds cannot certify a gap wider than one grid cell.
    pub(crate) fn from_bodies(
        old: &CutCellGeometry,
        next: &CutCellGeometry,
        motions: &[BodyMotion],
        limit: usize,
        mut cancelled: impl FnMut() -> bool,
    ) -> std::result::Result<Self, Error> {
        let mut work = Work {
            remaining: MAX_VISITS,
            cancelled: &mut cancelled,
        };
        work.poll()?;
        let mut budget = Budget { used: 0, limit };
        if motions.len() != old.body_count() || old.body_count() != next.body_count() {
            return Err(Failure::from(Invalid::InvalidShell).into());
        }
        let mut owners: Vec<Cover> = Vec::new();
        let mut paths = Vec::new();
        let single;
        let all = if let [one] = motions {
            single = Motion::new(old, next, 0, *one, &mut work)?;
            std::slice::from_ref(&single)
        } else {
            budget
                .reserve(&mut owners, motions.len())
                .map_err(Failure::from)?;
            budget
                .reserve(&mut paths, motions.len())
                .map_err(Failure::from)?;
            for (owner, &desc) in motions.iter().enumerate() {
                let motion = Motion::new(old, next, owner, desc, &mut work)?;
                let mut cover = motion.cover(old, next)?;
                budget
                    .charge(budget.used + cover.allocated_bytes())
                    .map_err(Failure::from)?;
                let room = limit - budget.used;
                for (other, path) in owners.iter_mut().zip(&paths) {
                    let path: &Motion = path;
                    let before = other.allocated_bytes() + cover.allocated_bytes();
                    Cover::certify::<Failure>(
                        [&mut *other, &mut cover],
                        [&|| path.touched(old, room), &|| motion.touched(old, room)],
                    )?;
                    let added = other.allocated_bytes() + cover.allocated_bytes() - before;
                    budget.charge(budget.used + added).map_err(Failure::from)?;
                }
                owners.push(cover);
                paths.push(motion);
            }
            paths.as_slice()
        };
        let mut pieces = Vec::new();
        // The openings at a body at rest do not change. The caller has them.
        for motion in all.iter().filter(|m| all.len() == 1 || !m.at_rest()) {
            motion.rasterize(old, next, &mut pieces, &mut budget, &mut work)?;
        }
        motion::reduce(&mut pieces, &mut work)?;
        let mut sweep = Self {
            grid: old.geometry().clone(),
            runs: array::from_fn(|_| Vec::new()),
            owners,
            transient_blocking: false,
            peak: 0,
        };
        sweep.collect(&mut pieces, old, next, &mut budget, &mut work)?;
        sweep.peak = budget.used;
        debug_assert_eq!(
            sweep.construction_bytes(),
            sweep.allocated_bytes()
                + pieces.capacity() * size_of::<Patch>()
                + paths.capacity() * size_of::<Motion>()
        );
        sweep.verify(all, &pieces, old, next, &mut work)?;
        work.poll()?;
        Ok(sweep)
    }

    pub(crate) fn allocated_bytes(&self) -> usize {
        self.runs
            .iter()
            .map(|v| v.capacity() * size_of::<Run>())
            .sum::<usize>()
            + self.owners.capacity() * size_of::<Cover>()
            + self
                .owners
                .iter()
                .map(Cover::allocated_bytes)
                .sum::<usize>()
    }

    // An initially blocked face can open at t = 0 and have no stored
    // moment run. Ownership therefore follows the swept bounds.
    fn owner(&self, p: Cell, face: Option<Axis>) -> Option<usize> {
        if self.owners.is_empty() {
            return Some(0);
        }
        self.owners.iter().position(|b| b.covers(p, face))
    }

    pub(crate) fn cell_body(&self, cell: usize) -> Option<usize> {
        if cell >= self.grid.cell_len() {
            return None;
        }
        self.owner(coordinate(self.grid.counts(), cell), None)
    }

    pub(crate) fn face_body(&self, axis: Axis, face: usize) -> Option<usize> {
        if face >= self.grid.face_len(axis) {
            return None;
        }
        self.owner(coordinate(self.grid.face_counts(axis), face), Some(axis))
    }

    /// True without a trace of a moving body, where [Self::face] reports a
    /// fully open face. If both poses cover the same part of such a face, a
    /// body at rest does, and that part is also the mean.
    pub(crate) fn untraced(&self, axis: Axis, face: usize) -> bool {
        let p = coordinate(self.grid.face_counts(axis), face);
        self.find(axis.index(), p).is_none()
    }

    pub(crate) fn construction_bytes(&self) -> usize {
        self.peak
    }

    /// True when a face that is fully open at both poses has a smaller
    /// mean opening during the step. A transient opening between two
    /// closed endpoints instead rejects construction for a shorter step.
    pub(crate) fn has_transient_blocking(&self) -> bool {
        self.transient_blocking
    }
}
