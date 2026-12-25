//! Recover a common value for both cells sharing each MAC face. A run
//! replaces a whole interval between two successive projected patches,
//! so the fully blocked interior needs no per-face storage.
use super::{
    Axis, Budget, Cell, CutCellGeometry, Invalid, MeshSweep, Moment, Motion, Patch, Point, ROUND,
    Result, Sum, SweptAperture, Work,
};
use crate::cut_cell::coordinate;
use std::array;

const OPEN: Moment = [1., 0., 0., 0.];
const CLOSED: Moment = [0.; 4];

#[derive(Debug)]
pub(super) struct Run {
    first: usize,
    last: usize,
    moment: Moment,
}

// Each line is contiguous in this order. The final order for d=0
// coincides with the grid's cell order, apart from the extra face.
fn key(shape: Cell, d: usize, p: Cell) -> usize {
    let e = (d + 1) % 3;
    let f = (d + 2) % 3;
    (p[f] * shape[e] + p[e]) * (shape[d] + 1) + p[d]
}

pub(super) fn aperture(mut raw: Moment) -> Result<Moment> {
    if raw.iter().any(|x| !x.is_finite()) {
        return Err(Invalid::InsufficientPrecision.into());
    }
    // The same endpoint tolerance as the static lattice rasterizer.
    if raw[0].abs() <= ROUND || (1. - raw[0]).abs() <= ROUND {
        if raw[1..].iter().any(|v| v.abs() > ROUND) {
            return Err(Invalid::InsufficientPrecision.into());
        }
        return Ok(if raw[0] < 0.5 { CLOSED } else { OPEN });
    }
    let a = raw[0];
    if !(0.0..=1.).contains(&a) {
        return Err(Invalid::InsufficientPrecision.into());
    }
    for x in &mut raw[1..] {
        if x.abs() > 0.5 * a + ROUND {
            return Err(Invalid::InsufficientPrecision.into());
        }
        *x = x.clamp(-0.5 * a, 0.5 * a);
    }
    Ok(raw)
}

impl MeshSweep {
    pub(crate) fn face(
        &self,
        axis: Axis,
        face: usize,
    ) -> std::result::Result<SweptAperture, Invalid> {
        if face >= self.grid.face_len(axis) {
            return Err(Invalid::UnsupportedGrid);
        }
        let p = coordinate(self.grid.face_counts(axis), face);
        let d = axis.index();
        let [a, u, v, t] = self.lookup(d, p);
        let e = (d + 1) % 3;
        let f = (d + 2) % 3;
        let h = self.grid.spacing();
        let area_m2 = (h[e] * h[f]) * a;
        if a > 0. && !area_m2.is_normal() {
            return Err(Invalid::InsufficientPrecision);
        }
        let mut center = self
            .grid
            .face_position(axis, p)
            .ok_or(Invalid::UnsupportedGrid)?;
        let mut time_fraction = 0.5;
        if a > 0. {
            center[e] += h[e] * (u / a);
            center[f] += h[f] * (v / a);
            time_fraction += t / a;
        }
        Ok(SweptAperture {
            area_m2,
            centroid_m: center,
            time_fraction,
        })
    }

    fn lookup(&self, d: usize, p: Cell) -> Moment {
        self.find(d, p).unwrap_or(OPEN)
    }

    pub(super) fn find(&self, d: usize, p: Cell) -> Option<Moment> {
        let at = key(self.grid.counts(), d, p);
        let runs = &self.runs[d];
        let i = runs.partition_point(|r| r.last < at);
        runs.get(i).filter(|r| r.first <= at).map(|r| r.moment)
    }

    pub(super) fn collect(
        &mut self,
        pieces: &mut [Patch],
        old: &CutCellGeometry,
        next: &CutCellGeometry,
        budget: &mut Budget,
        work: &mut Work<'_>,
    ) -> Result<()> {
        let shape = self.grid.counts();
        let h = self.grid.spacing();
        for axis in Axis::ALL.into_iter().rev() {
            work.poll()?;
            let d = axis.index();
            let full = h[(d + 1) % 3] * h[(d + 2) % 3];
            // Each column starts with the patches beyond its low end. Those
            // of other axes do not matter here.
            pieces.sort_unstable_by_key(|p| {
                let at = key(shape, d, p.coordinates());
                (!p.counts_along(d), at, p.beyond == 0, p.owner)
            });
            let count = pieces.partition_point(|p| p.counts_along(d));
            let pieces = &pieces[..count];
            work.poll()?;
            let mut sums = [Sum::default(); 4];
            for (i, piece) in pieces.iter().enumerate() {
                work.visit()?;
                for (sum, x) in sums.iter_mut().zip(piece.values[d]) {
                    sum.add(x);
                }
                let mut moment = sums.map(Sum::value);
                moment[0] += 1.;
                let moment = aperture(moment)?;
                // First and last face that this moment applies to.
                let mut p = piece.coordinates();
                p[d] += usize::from(piece.beyond == 0);
                let first = key(shape, d, p);
                let next_piece = pieces.get(i + 1).filter(|r| {
                    key(shape, d, r.coordinates()) / (shape[d] + 1) == first / (shape[d] + 1)
                });
                let mut q = p;
                if let Some(r) = next_piece.filter(|r| r.owner == piece.owner) {
                    q = r.coordinates();
                } else {
                    sums = [Sum::default(); 4];
                    if moment == OPEN {
                        // An interior shell leaves both the intervening gap
                        // and exterior faces open. Reset the signed prefix
                        // before accumulating another independently moving body.
                        continue;
                    }
                    // Only a solid that crosses the high end stays closed.
                    if next_piece.is_some() || !old.crossed()[d][1] {
                        return Err(Invalid::InsufficientPrecision.into());
                    }
                    q[d] = shape[d];
                }
                self.transient_blocking |= inspect(
                    (old, next),
                    axis,
                    [p, q],
                    moment[0],
                    full,
                    usize::from(piece.owner),
                    work,
                )?;
                if moment == OPEN {
                    continue;
                }
                let last = key(shape, d, q);
                budget.push(
                    &mut self.runs[d],
                    Run {
                        first,
                        last,
                        moment,
                    },
                )?;
            }
        }
        Ok(())
    }

    // Rigid velocity is affine in the transverse coordinates and in time.
    // Its flux on a face is therefore determined by precisely these four
    // moments. Compare independently with the measured endpoint volumes,
    // in units of one voxel, before returning any aperture to the solver.
    pub(super) fn verify(
        &self,
        motions: &[Motion],
        pieces: &[Patch],
        old: &CutCellGeometry,
        next: &CutCellGeometry,
        work: &mut Work<'_>,
    ) -> Result<()> {
        let mut cells = pieces
            .iter()
            .filter(|p| p.beyond == 0)
            .map(|p| {
                (
                    self.grid.cell_unchecked(p.coordinates()),
                    usize::from(p.owner),
                )
            })
            .peekable();
        let volume = self.grid.cell_volume();
        for (i, (&a, &b)) in old
            .fluid_volumes()
            .iter()
            .zip(next.fluid_volumes())
            .enumerate()
        {
            if i % 1024 == 0 {
                work.poll()?;
            }
            if cells.peek().is_none_or(|&(j, _)| i != j) {
                if a != b {
                    return Err(Invalid::UnresolvedCell { cell: i }.into());
                }
                continue;
            }
            let (_, owner) = cells.next().ok_or(Invalid::InvalidShell)?;
            if motions.len() > 1
                && (self.cell_body(i) != Some(owner)
                    || (a < volume && old.cell_body(i) != Some(owner))
                    || (b < volume && next.cell_body(i) != Some(owner)))
            {
                return Err(Invalid::BodyClearance.into());
            }
            let motion = &motions[owner];
            let point = coordinate(self.grid.counts(), i);
            let velocity = motion.midpoint_velocity(point.map(|k| k as f64 + 0.5));
            let mut rate = Sum::default();
            for d in 0..3 {
                let mut high = point;
                high[d] += 1;
                let lo = self.lookup(d, point);
                let hi = self.lookup(d, high);
                let [area, x, y, t]: Moment = array::from_fn(|j| hi[j] - lo[j]);
                let mut offset: Point = motion.shift.map(|v| -v * t);
                offset[(d + 1) % 3] += x;
                offset[(d + 2) % 3] += y;
                rate.add(velocity[d] * area + motion.angle * motion.spin(offset)[d]);
            }
            let error = (rate.value() - (a - b) / volume).abs();
            if !error.is_finite() || error > 16. * ROUND {
                return Err(Invalid::UnresolvedCell { cell: i }.into());
            }
        }
        Ok(())
    }
}

fn inspect(
    (old, next): (&CutCellGeometry, &CutCellGeometry),
    axis: Axis,
    [mut p, q]: [Cell; 2],
    area: f64,
    full: f64,
    owner: usize,
    work: &mut Work<'_>,
) -> Result<bool> {
    let grid = old.geometry();
    let d = axis.index();
    let mut transient = false;
    for k in p[d]..=q[d] {
        work.visit()?;
        p[d] = k;
        let i = grid.face_unchecked(axis, p);
        let a = old.open_areas(axis)[i];
        let b = next.open_areas(axis)[i];
        if old.body_count() > 1
            && ((a < full && old.face_body(axis, i) != Some(owner))
                || (b < full && next.face_body(axis, i) != Some(owner)))
        {
            return Err(Invalid::BodyClearance.into());
        }
        if a == 0. && b == 0. && area > super::BRIEF {
            // The pressure and transport graphs are built on the union
            // of endpoint links. A link missed by both needs a substep.
            // A sliver open at one end can have a mean that rounds to zero.
            return Err(Invalid::UnresolvedCell {
                cell: grid.cell_unchecked(p),
            }
            .into());
        }
        transient |= area < 1. && a == full && b == full;
    }
    Ok(transient)
}
