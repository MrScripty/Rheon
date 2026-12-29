//! Conservative spatial bounds for each independently moving solid.
//!
//! A unit lattice cell spans |nx| + |ny| + |nz| along a direction n.
//! A wider gap in any one direction certifies different owners. A
//! concave bracket can surround another body, so also bound successive
//! cross sections of the shell. Any one full set of sections covers
//! the solid, even if a section has multiple disconnected components.
//! Solids that interlock more closely are compared cell by cell.
use super::{Axis, Bounds, Cells, CollisionMesh, Error, Point, Scale};
use std::{array, sync::Arc};

const SLICES: usize = 8;
const DIRECTIONS: [Point; 10] = [
    [1., 1., 0.],
    [1., -1., 0.],
    [0., 1., 1.],
    [0., 1., -1.],
    [1., 0., 1.],
    [1., 0., -1.],
    [1., 1., 1.],
    [1., 1., -1.],
    [1., -1., 1.],
    [1., -1., -1.],
];

#[derive(Debug, Clone, Copy, PartialEq)]
struct Span {
    lo: f64,
    hi: f64,
}

impl Span {
    const EMPTY: Self = Self {
        lo: f64::INFINITY,
        hi: f64::NEG_INFINITY,
    };

    fn include(&mut self, x: f64) {
        self.lo = self.lo.min(x);
        self.hi = self.hi.max(x);
    }
}

impl Bounds {
    pub(in crate::cut_cell) const EMPTY: Self = Self {
        lo: [f64::INFINITY; 3],
        hi: [f64::NEG_INFINITY; 3],
    };

    fn include(&mut self, p: Point) {
        for (i, v) in p.into_iter().enumerate() {
            self.lo[i] = self.lo[i].min(v);
            self.hi[i] = self.hi[i].max(v);
        }
    }

    fn projection(self, n: Point) -> Span {
        let mut lo = 0.;
        let mut hi = 0.;
        for (i, v) in n.into_iter().enumerate() {
            let a = v * self.lo[i];
            let b = v * self.hi[i];
            lo += a.min(b);
            hi += a.max(b);
        }
        Span { lo, hi }
    }

    // Vertex positions and edge/plane intersections include the extrema
    // of a clipped triangle. At a fixed slice coordinate, each transverse
    // extreme of a closed solid is attained on its surface. No assumption
    // about the convexity, winding or triangulation is needed.
    fn section(&mut self, d: usize, low: f64, high: f64, triangle: [Point; 3]) {
        for (i, p) in triangle.into_iter().enumerate() {
            if low <= p[d] && p[d] <= high {
                self.include(p);
            }
            let q = triangle[(i + 1) % 3];
            let (a, b) = if p[d] < q[d] { (p, q) } else { (q, p) };
            for at in [low, high] {
                if a[d] < at && at < b[d] {
                    let t = (at - a[d]) / (b[d] - a[d]);
                    self.include(array::from_fn(|j| a[j] + t * (b[j] - a[j])));
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(in crate::cut_cell) struct Cover {
    pub outer: Bounds,
    spans: [Span; DIRECTIONS.len()],
    sections: [[Bounds; SLICES]; 3],
    /// Present if the bounds overlap those of another solid.
    cells: Option<Arc<Cells>>,
}

impl Cover {
    pub(in crate::cut_cell) fn allocated_bytes(&self) -> usize {
        self.cells.as_ref().map_or(0, |c| c.allocated_bytes())
    }

    fn difference(outer: Bounds, domain: Bounds) -> Bounds {
        Bounds {
            lo: array::from_fn(|d| outer.lo[d] - domain.lo[d]),
            hi: array::from_fn(|d| outer.hi[d] - domain.hi[d]),
        }
    }

    /// Rounding allowance around the exact bounds of the mesh.
    pub(super) fn margin(&self, domain: Bounds) -> Bounds {
        Self::difference(self.outer, domain)
    }

    /// Require a gap wider than a cell between two solids. Find the cells
    /// that each can touch only if their bounds do not show it.
    pub(in crate::cut_cell) fn certify<E: From<Error> + Send>(
        [a, b]: [&mut Self; 2],
        find: [&(dyn Fn() -> Result<Cells, E> + Sync); 2],
    ) -> Result<(), E> {
        if a.separate(b) {
            return Ok(());
        }
        let missing = [a.cells.is_none(), b.cells.is_none()];
        let found = crate::parallel::map_costly(2, |i| missing[i].then(find[i]));
        for (cover, cells) in [&mut *a, &mut *b].into_iter().zip(found) {
            if let Some(cells) = cells {
                cover.cells = Some(Arc::new(cells?));
            }
        }
        match (&a.cells, &b.cells) {
            (Some(a), Some(b)) if a.separate(b) => Ok(()),
            _ => Err(Error::BodyClearance.into()),
        }
    }

    pub(super) fn new(mesh: &CollisionMesh, scale: &Scale, domain: Bounds) -> Self {
        let outer = domain.padded(scale);
        let mut spans = [Span::EMPTY; DIRECTIONS.len()];
        for &p in mesh.vertices() {
            let p = scale.lattice(p);
            for (span, n) in spans.iter_mut().zip(DIRECTIONS) {
                span.include(p[0] * n[0] + p[1] * n[1] + p[2] * n[2]);
            }
        }
        // Use the same world and lattice uncertainty on all supports.
        let margin = Self::difference(outer, domain);
        for (span, n) in spans.iter_mut().zip(DIRECTIONS) {
            let error = margin.projection(n);
            span.lo += error.lo;
            span.hi += error.hi;
        }
        let mut sections = [[Bounds::EMPTY; SLICES]; 3];
        for indices in mesh.triangles() {
            let triangle = indices.map(|i| scale.lattice(mesh.vertices()[i]));
            for (d, row) in sections.iter_mut().enumerate() {
                let mut low = outer.lo[d];
                for (j, cell) in row.iter_mut().enumerate() {
                    let t = (j + 1) as f64 / SLICES as f64;
                    let high = outer.lo[d] * (1. - t) + outer.hi[d] * t;
                    if !triangle.iter().all(|p| p[d] < low) && !triangle.iter().all(|p| p[d] > high)
                    {
                        cell.section(d, low, high, triangle);
                    }
                    low = high;
                }
            }
        }
        for b in sections.iter_mut().flatten() {
            if *b != Bounds::EMPTY {
                *b = b.padded(scale);
            }
        }
        Self {
            outer,
            spans,
            sections,
            cells: None,
        }
    }

    // A rigid map is affine in the material point. The componentwise
    // displacement bounds of all vertices therefore apply throughout
    // the solid. Retain the complete endpoint covers as well so a query
    // at either endpoint always agrees with the interval owner.
    pub(in crate::cut_cell) fn swept(&self, end: &Self, outer: Bounds, drift: Bounds) -> Self {
        let spans = array::from_fn(|i| {
            let offset = drift.projection(DIRECTIONS[i]);
            Span {
                lo: (self.spans[i].lo + offset.lo).min(end.spans[i].lo),
                hi: (self.spans[i].hi + offset.hi).max(end.spans[i].hi),
            }
        });
        let sections = array::from_fn(|d| {
            array::from_fn(|j| {
                let a = self.sections[d][j];
                let b = end.sections[d][j];
                Bounds {
                    lo: array::from_fn(|k| (a.lo[k] + drift.lo[k]).min(b.lo[k])),
                    hi: array::from_fn(|k| (a.hi[k] + drift.hi[k]).max(b.hi[k])),
                }
            })
        });
        Self {
            outer,
            spans,
            sections,
            cells: None,
        }
    }

    fn separate(&self, other: &Self) -> bool {
        if self.outer.separate(other.outer) {
            return true;
        }
        for ((a, b), n) in self.spans.iter().zip(other.spans).zip(DIRECTIONS) {
            let span = n.into_iter().map(f64::abs).sum::<f64>();
            if a.lo - b.hi > span || b.lo - a.hi > span {
                return true;
            }
        }
        // A single pair of complete covers must have every box pair
        // disjoint by more than the width of a cell on some axis.
        self.sections.iter().any(|left| {
            other
                .sections
                .iter()
                .any(|right| left.iter().all(|a| right.iter().all(|b| a.separate(*b))))
        })
    }

    pub(in crate::cut_cell) fn covers(&self, p: [usize; 3], face: Option<Axis>) -> bool {
        if !self.outer.covers(p, face) {
            return false;
        }
        let query = Bounds {
            lo: p.map(|v| v as f64),
            hi: array::from_fn(|i| p[i] as f64 + f64::from(face != Some(Axis::ALL[i]))),
        };
        self.spans.iter().zip(DIRECTIONS).all(|(s, n)| {
            let r = query.projection(n);
            s.lo <= r.hi && r.lo <= s.hi
        }) && self
            .sections
            .iter()
            .all(|row| row.iter().any(|b| b.covers(p, face)))
            && self.cells.as_ref().is_none_or(|cells| {
                // A face belongs to the closed cells on both of its sides.
                let mut low = p;
                if let Some(axis) = face {
                    low[axis.index()] = low[axis.index()].saturating_sub(1);
                }
                cells.contains(p) || cells.contains(low)
            })
    }
}
