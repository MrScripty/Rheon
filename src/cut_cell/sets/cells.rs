//! The grid cells that one solid can touch, for solids that no simple
//! bound can separate, such as an impeller inside its housing.
//!
//! Mark every cell whose closed box meets the surface anywhere along its
//! path. Then fill the cells that a walk from outside cannot reach. A
//! passage narrower than a cell counts as solid, which is safe. Cells are
//! stored in blocks of 8³, so the memory follows the area of the surface.
use super::{Bounds, Error, Point};
use crate::cut_cell::OVERHANG;
use std::array;

const SIDE: usize = 8;
/// Added to every position, so that a solid may cross the low outer walls.
const SHIFT: usize = 2 * OVERHANG;
/// Split triangles until they span at most this many cells per axis.
const PIECE: f64 = 2.;
/// Closed boxes touch when they share a plane.
const TOUCH: f64 = 1e-9;

type Mask = [u64; SIDE];

/// Start of a point and its displacement during the motion, in cell units.
pub(in crate::cut_cell) type Path = [Point; 2];

#[derive(Debug, Clone, Copy, PartialEq)]
enum Block {
    Empty,
    Full,
    Mixed(u32),
}

#[derive(Debug, PartialEq)]
pub(in crate::cut_cell) struct Cells {
    /// First and number of blocks per axis. Blocks start at multiples of 8.
    first: [usize; 3],
    count: [usize; 3],
    blocks: Vec<Block>,
    masks: Vec<Mask>,
}

fn sub(a: Point, b: Point) -> Point {
    array::from_fn(|d| a[d] - b[d])
}

fn cross(a: Point, b: Point) -> Point {
    array::from_fn(|d| a[(d + 1) % 3] * b[(d + 2) % 3] - a[(d + 2) % 3] * b[(d + 1) % 3])
}

fn dot(a: Point, b: Point) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Separating axes of a triangle and a box about the origin. Never miss
/// a contact by rounding.
fn meets(t: [Point; 3], half: Point) -> bool {
    let apart = |n: Point| {
        let radius = (0..3).map(|d| n[d].abs() * half[d]).sum::<f64>();
        let p = t.map(|v| dot(n, v));
        let lo = p.into_iter().fold(f64::INFINITY, f64::min);
        let hi = p.into_iter().fold(f64::NEG_INFINITY, f64::max);
        let slack = 1e-12 * (radius + lo.abs().max(hi.abs()));
        lo > radius + slack || hi < -radius - slack
    };
    let edges = [sub(t[1], t[0]), sub(t[2], t[1]), sub(t[0], t[2])];
    if apart(cross(edges[0], edges[1])) {
        return false;
    }
    (0..3).all(|d| {
        let mut axis = [0.; 3];
        axis[d] = 1.;
        !apart(axis) && edges.iter().all(|&e| !apart(cross(axis, e)))
    })
}

/// Grow the seeds through the free cells of one block.
fn grow(mut seeds: Mask, free: Mask) -> Mask {
    const LOW: u64 = 0x0101_0101_0101_0101;
    loop {
        let old = seeds;
        for z in 0..SIDE {
            let m = seeds[z];
            let mut next = m | (m << 1 & !LOW) | (m >> 1 & !(LOW << 7)) | m << 8 | m >> 8;
            if z > 0 {
                next |= seeds[z - 1];
            }
            if z + 1 < SIDE {
                next |= seeds[z + 1];
            }
            seeds[z] = next & free[z];
        }
        if seeds == old {
            return seeds;
        }
    }
}

/// The cells next to `m` in the neighbour across one face of its block.
fn across(m: Mask, axis: usize, high: bool) -> Mask {
    const LOW: u64 = 0x0101_0101_0101_0101;
    match (axis, high) {
        (0, true) => m.map(|w| w >> 7 & LOW),
        (0, false) => m.map(|w| (w & LOW) << 7),
        (1, true) => m.map(|w| w >> 56),
        (1, false) => m.map(|w| w << 56),
        (_, true) => array::from_fn(|z| if z == 0 { m[SIDE - 1] } else { 0 }),
        (_, false) => array::from_fn(|z| if z == SIDE - 1 { m[0] } else { 0 }),
    }
}

/// Bounds on the displacement of a triangle, starting from rest. Within a
/// triangle the displacement is affine in the position.
fn drift(t: &[Path; 3], extra: Bounds) -> Bounds {
    let bound = |d: usize, pick: fn(f64, f64) -> f64| {
        let ends = t.iter().map(|[_, step]| step[d]);
        ends.fold(0., pick)
    };
    Bounds {
        lo: array::from_fn(|d| bound(d, f64::min) + extra.lo[d]),
        hi: array::from_fn(|d| bound(d, f64::max) + extra.hi[d]),
    }
}

impl Cells {
    /// Every point stays within `extra` of its straight path. This also
    /// covers any rounding, in cell units.
    pub fn new(
        triangles: impl Iterator<Item = [Path; 3]> + Clone,
        extra: Bounds,
        limit: usize,
    ) -> Result<Self, Error> {
        let triangles = triangles.map(|t| t.map(|[p, step]| [p.map(|v| v + SHIFT as f64), step]));
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        for [p, step] in triangles.clone().flatten() {
            for d in 0..3 {
                lo[d] = lo[d].min(p[d] + step[d].min(0.) + extra.lo[d] - TOUCH);
                hi[d] = hi[d].max(p[d] + step[d].max(0.) + extra.hi[d] + TOUCH);
            }
        }
        if lo.iter().chain(&hi).any(|v| !v.is_finite()) {
            return Err(Error::InsufficientPrecision);
        }
        // The caller checks the path against the longest overhang.
        let block = |v: f64| v.max(0.) as usize / SIDE;
        let first = lo.map(block);
        let count = array::from_fn(|d| block(hi[d]) + 1 - first[d]);
        let total = count
            .into_iter()
            .try_fold(1_usize, usize::checked_mul)
            .ok_or(Error::CapacityOverflow)?;
        let mut cells = Self {
            first,
            count,
            blocks: Vec::new(),
            masks: Vec::new(),
        };
        cells.check(total, 0, limit)?;
        cells
            .blocks
            .try_reserve_exact(total)
            .map_err(|_| Error::AllocationFailed)?;
        cells.blocks.resize(total, Block::Empty);
        let mut stack = Vec::new();
        for t in triangles {
            stack.push(t);
            while let Some(t) = stack.pop() {
                cells.surface(t, extra, &mut stack, limit)?;
            }
        }
        cells.fill()?;
        cells.masks.shrink_to_fit();
        Ok(cells)
    }

    fn check(&self, blocks: usize, masks: usize, limit: usize) -> Result<(), Error> {
        let required = blocks * size_of::<Block>() + masks * size_of::<Mask>();
        if required > limit {
            return Err(Error::BufferLimit { required, limit });
        }
        Ok(())
    }

    pub fn allocated_bytes(&self) -> usize {
        self.blocks.capacity() * size_of::<Block>() + self.masks.capacity() * size_of::<Mask>()
    }

    fn surface(
        &mut self,
        path: [Path; 3],
        extra: Bounds,
        stack: &mut Vec<[Path; 3]>,
        limit: usize,
    ) -> Result<(), Error> {
        let drift = drift(&path, extra);
        let half: Point = array::from_fn(|d| 0.5 + 0.5 * (drift.hi[d] - drift.lo[d]));
        let t = path.map(|[p, _]| array::from_fn(|d| p[d] + 0.5 * (drift.lo[d] + drift.hi[d])));
        let bound = |d: usize| {
            let v = t.map(|p: Point| p[d]);
            [
                v.into_iter().fold(f64::INFINITY, f64::min),
                v.into_iter().fold(f64::NEG_INFINITY, f64::max),
            ]
        };
        let bounds: [[f64; 2]; 3] = array::from_fn(bound);
        if bounds.iter().any(|[lo, hi]| hi - lo > PIECE) {
            // Halve the edge that is longest on any axis.
            let length = |i: usize| {
                let e = sub(t[(i + 1) % 3], t[i]);
                e.into_iter().fold(0., |m: f64, v| m.max(v.abs()))
            };
            let i = (0..3)
                .max_by(|&a, &b| length(a).total_cmp(&length(b)))
                .unwrap_or(0);
            let [a, b, c] = [path[i], path[(i + 1) % 3], path[(i + 2) % 3]];
            let middle = array::from_fn(|k| array::from_fn(|d| 0.5 * a[k][d] + 0.5 * b[k][d]));
            stack.extend([[a, middle, c], [middle, b, c]]);
            return Ok(());
        }
        let grown = half.map(|v| v - 0.5 + TOUCH);
        let low: [usize; 3] = array::from_fn(|d| {
            let first = (bounds[d][0] - grown[d]).ceil() - 1.;
            (first.max(0.) as usize).max(self.first[d] * SIDE)
        });
        let high: [usize; 3] = array::from_fn(|d| {
            let end = (bounds[d][1] + grown[d]).max(0.) as usize;
            end.min((self.first[d] + self.count[d]) * SIDE - 1)
        });
        for z in low[2]..=high[2] {
            for y in low[1]..=high[1] {
                for x in low[0]..=high[0] {
                    let p = [x, y, z];
                    if self.marked(p) {
                        continue;
                    }
                    let center = p.map(|v| v as f64 + 0.5);
                    if meets(t.map(|v| sub(v, center)), half.map(|v| v + TOUCH)) {
                        self.mark(p, limit)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn block(&self, p: [usize; 3]) -> Option<usize> {
        let mut q = [0; 3];
        for d in 0..3 {
            q[d] = (p[d] / SIDE).checked_sub(self.first[d])?;
            if q[d] >= self.count[d] {
                return None;
            }
        }
        Some(q[0] + self.count[0] * (q[1] + self.count[1] * q[2]))
    }

    fn mark(&mut self, p: [usize; 3], limit: usize) -> Result<(), Error> {
        let b = self.block(p).ok_or(Error::ExteriorClearance)?;
        if self.blocks[b] == Block::Empty {
            let id = u32::try_from(self.masks.len()).map_err(|_| Error::CapacityOverflow)?;
            if self.masks.len() == self.masks.capacity() {
                let more = self.masks.len().max(16);
                self.check(self.blocks.capacity(), self.masks.len() + more, limit)?;
                self.masks
                    .try_reserve_exact(more)
                    .map_err(|_| Error::AllocationFailed)?;
            }
            self.masks.push([0; SIDE]);
            self.blocks[b] = Block::Mixed(id);
        }
        if let Block::Mixed(id) = self.blocks[b] {
            self.masks[id as usize][p[2] % SIDE] |= 1 << (p[0] % SIDE + SIDE * (p[1] % SIDE));
        }
        Ok(())
    }

    /// Mark all cells that are not connected to the edge of the box.
    fn fill(&mut self) -> Result<(), Error> {
        let mut outside = Vec::new();
        outside
            .try_reserve_exact(self.masks.len())
            .map_err(|_| Error::AllocationFailed)?;
        outside.resize(self.masks.len(), [0_u64; SIDE]);
        // Until the end, Full stands for an empty block that was not reached.
        for b in &mut self.blocks {
            if *b == Block::Empty {
                *b = Block::Full;
            }
        }
        let mut stack = Vec::new();
        let [nx, ny, nz] = self.count;
        for (b, _) in self.blocks.iter().enumerate() {
            let q = [b % nx, b / nx % ny, b / (nx * ny)];
            for d in 0..3 {
                for high in [false, true] {
                    if q[d] == if high { self.count[d] - 1 } else { 0 } {
                        stack.push((q, across([u64::MAX; SIDE], d, !high)));
                    }
                }
            }
        }
        while let Some((q, seeds)) = stack.pop() {
            let new = match &mut self.blocks[q[0] + nx * (q[1] + ny * q[2])] {
                Block::Empty => continue,
                block @ Block::Full => {
                    *block = Block::Empty;
                    [u64::MAX; SIDE]
                }
                Block::Mixed(id) => {
                    let (solid, out) = (&self.masks[*id as usize], &mut outside[*id as usize]);
                    let free = array::from_fn(|z| !solid[z] & !out[z]);
                    let new = grow(array::from_fn(|z| seeds[z] & free[z]), free);
                    for (o, n) in out.iter_mut().zip(new) {
                        *o |= n;
                    }
                    new
                }
            };
            if new == [0; SIDE] {
                continue;
            }
            for d in 0..3 {
                for high in [false, true] {
                    let edge = if high { [nx, ny, nz][d] - 1 } else { 0 };
                    let next = across(new, d, high);
                    if q[d] != edge && next != [0; SIDE] {
                        let mut r = q;
                        r[d] = if high { q[d] + 1 } else { q[d] - 1 };
                        stack.push((r, next));
                    }
                }
            }
        }
        for (mask, out) in self.masks.iter_mut().zip(outside) {
            *mask = out.map(|w| !w);
        }
        Ok(())
    }

    pub fn contains(&self, p: [usize; 3]) -> bool {
        self.marked(p.map(|v| v + SHIFT))
    }

    fn marked(&self, p: [usize; 3]) -> bool {
        match self.block(p).map(|b| self.blocks[b]) {
            None | Some(Block::Empty) => false,
            Some(Block::Full) => true,
            Some(Block::Mixed(id)) => {
                self.masks[id as usize][p[2] % SIDE] >> (p[0] % SIDE + SIDE * (p[1] % SIDE)) & 1
                    == 1
            }
        }
    }

    /// Whether a cell that neither solid can touch lies between them.
    pub fn separate(&self, other: &Self) -> bool {
        let [nx, ny, _] = self.count;
        for (b, &block) in self.blocks.iter().enumerate() {
            let mask = match block {
                Block::Empty => continue,
                Block::Full => [u64::MAX; SIDE],
                Block::Mixed(id) => self.masks[id as usize],
            };
            let q = [b % nx, b / nx % ny, b / (nx * ny)];
            let origin: [usize; 3] = array::from_fn(|d| (self.first[d] + q[d]) * SIDE);
            let around = |p: [usize; 3], reach: usize| {
                (0..27).map(move |i| {
                    let step = [i % 3, i / 3 % 3, i / 9];
                    array::from_fn::<_, 3, _>(|d| (p[d] + step[d] * reach).wrapping_sub(reach))
                })
            };
            let near = around(origin, SIDE)
                .filter_map(|p| other.block(p))
                .any(|b| other.blocks[b] != Block::Empty);
            if !near {
                continue;
            }
            for (z, mut word) in mask.into_iter().enumerate() {
                while word != 0 {
                    let i = word.trailing_zeros() as usize;
                    word &= word - 1;
                    let p = [origin[0] + i % SIDE, origin[1] + i / SIDE, origin[2] + z];
                    if around(p, 1).any(|p| other.marked(p)) {
                        return false;
                    }
                }
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STILL: Bounds = Bounds {
        lo: [0.; 3],
        hi: [0.; 3],
    };

    fn cuboid(lo: Point, hi: Point) -> Vec<[Point; 3]> {
        let p = |i: usize| array::from_fn(|d| if i >> d & 1 == 0 { lo[d] } else { hi[d] });
        [
            [0, 4, 6],
            [0, 6, 2],
            [1, 3, 7],
            [1, 7, 5],
            [0, 1, 5],
            [0, 5, 4],
            [2, 6, 7],
            [2, 7, 3],
            [0, 2, 3],
            [0, 3, 1],
            [4, 5, 7],
            [4, 7, 6],
        ]
        .into_iter()
        .map(|t| t.map(p))
        .collect()
    }

    fn still(t: &[[Point; 3]]) -> impl Iterator<Item = [Path; 3]> + Clone {
        t.iter().map(|t| t.map(|p| [p, [0.; 3]]))
    }

    fn cells(t: &[[Point; 3]], extra: Bounds) -> Cells {
        Cells::new(still(t), extra, 1 << 24).unwrap()
    }

    #[test]
    fn a_box_and_its_path_cover_exactly_the_cells_they_touch() {
        let t = cuboid([3.5, 4.25, 9.5], [30.5, 20.75, 40.25]);
        let moving = Bounds {
            lo: [-1.25, 0., 0.],
            hi: [0., 0., 2.],
        };
        for (drift, lo, hi) in [
            (STILL, [3, 4, 9], [30, 20, 40]),
            (moving, [2, 4, 9], [30, 20, 42]),
        ] {
            let c = cells(&t, drift);
            for z in 0..50 {
                for y in 0..30 {
                    for x in 0..40 {
                        let p = [x, y, z];
                        let inside = (0..3).all(|d| (lo[d]..=hi[d]).contains(&p[d]));
                        assert_eq!(c.contains(p), inside, "{p:?}");
                    }
                }
            }
        }
        // Closed cells on both sides touch a wall on a grid plane.
        let c = cells(&cuboid([8., 8., 8.], [16., 16., 16.]), STILL);
        assert!(c.contains([7, 12, 12]) && c.contains([16, 12, 12]));
        assert!(!c.contains([6, 12, 12]) && !c.contains([17, 12, 12]));
    }

    #[test]
    fn a_body_in_a_cup_needs_one_untouched_cell_all_around() {
        // Five slabs form an open cup. Faces inside its material change
        // nothing because the slabs overlap in whole cells.
        let mut cup = cuboid([2.5, 2.5, 2.5], [29.5, 4.5, 29.5]);
        for (lo, hi) in [
            ([2.5, 2.5, 2.5], [4.5, 25.5, 29.5]),
            ([27.5, 2.5, 2.5], [29.5, 25.5, 29.5]),
            ([2.5, 2.5, 2.5], [29.5, 25.5, 4.5]),
            ([2.5, 2.5, 27.5], [29.5, 25.5, 29.5]),
        ] {
            cup.extend(cuboid(lo, hi));
        }
        let cup = cells(&cup, STILL);
        assert!(!cup.contains([16, 12, 16]));
        for (gap, free) in [(2.75, true), (2.25, true), (1.25, false), (0.25, false)] {
            let lo = 4.5 + gap;
            let body = cells(&cuboid([lo, lo, lo], [20.5, 30.5, 20.5]), STILL);
            assert_eq!(cup.separate(&body), free, "{gap}");
            assert_eq!(body.separate(&cup), free, "{gap}");
        }
        // Material that encloses a body completely is not a gap.
        let block = cells(&cuboid([2.5; 3], [40.5; 3]), STILL);
        let core = cells(&cuboid([18.5; 3], [22.5; 3]), STILL);
        assert!(!block.separate(&core) && !core.separate(&block));
    }

    #[test]
    fn slanted_triangles_mark_the_cells_that_samples_hit() {
        let t = [[1.3, 2.1, 3.7], [28.9, 11.2, 6.4], [9.6, 25.8, 21.3]];
        let mut c = cells(&[t], STILL);
        let mut hit = std::collections::BTreeSet::new();
        for i in 0..=600 {
            for j in 0..=600 - i {
                let [a, b] = [i, j].map(|v| f64::from(v) / 600.);
                let p: Point =
                    array::from_fn(|d| t[0][d] + a * (t[1][d] - t[0][d]) + b * (t[2][d] - t[0][d]));
                hit.insert(p.map(|v| v as usize));
            }
        }
        assert!(hit.iter().all(|&p| c.contains(p)));
        let marked = c
            .masks
            .iter_mut()
            .flatten()
            .map(|w| w.count_ones())
            .sum::<u32>() as usize;
        assert!(
            marked >= hit.len() && marked < hit.len() + hit.len() / 50,
            "{marked} {}",
            hit.len()
        );
    }

    #[test]
    fn storage_respects_its_limit() {
        let t = cuboid([1.5; 3], [90.5; 3]);
        let full = Cells::new(still(&t), STILL, usize::MAX).unwrap();
        assert!(full.allocated_bytes() < 91 * 91 * 91 / 8);
        assert!(matches!(
            Cells::new(still(&t), STILL, full.allocated_bytes() / 2),
            Err(Error::BufferLimit { .. })
        ));
    }
}
