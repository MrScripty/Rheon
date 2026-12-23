//! Recognize an upright rectangular shell from its actual side triangles.
//! The oriented corners remain tied to the first non-cap source triangle
//! during rigid motion. No vertex order, lengths or pivot are prescribed.
use super::polygon::{Line, Polygon, Xz, difference, horizontal};
use super::{Bounds, Error, Result, Split};
use crate::cut_cell::{ROUND, Scale};
use crate::{Axis, CollisionMesh};
use std::array;

#[derive(Debug, PartialEq, Clone, Copy)]
pub(super) struct Rectangle {
    pub(super) corners: [Xz; 4],
    pub(super) y: [f64; 2],
}

impl Rectangle {
    pub fn detect(mesh: &CollisionMesh, scale: &Scale) -> Result<Self> {
        let (min, max) = mesh.bounds();
        let points = |triangle: &[usize; 3]| triangle.map(|i| mesh.vertices()[i]);
        let side = mesh
            .triangles()
            .iter()
            .map(points)
            .find(|p| p.iter().any(|q| q[1] != p[0][1]))
            .ok_or(Error::InvalidShell)?;
        let origin = horizontal(side[0]);
        let mut direction = [0.; 2];
        let mut longest = 0.;
        for p in &side[1..] {
            let v = difference(horizontal(*p), origin);
            let length = v[0].hypot(v[1]);
            if length > longest {
                longest = length;
                direction = v.map(|x| x / length);
            }
        }
        if !longest.is_normal() {
            return Err(Error::InvalidShell);
        }
        let [u, v] = direction;
        let local = |p| {
            let [x, z] = difference(horizontal(p), origin);
            [x * u + z * v, -x * v + z * u]
        };
        let mut lo = [f64::INFINITY; 2];
        let mut hi = [f64::NEG_INFINITY; 2];
        for &p in mesh.vertices() {
            let q = local(p);
            for d in 0..2 {
                lo[d] = lo[d].min(q[d]);
                hi[d] = hi[d].max(q[d]);
            }
        }
        let size = difference(hi, lo);
        let tol = ROUND * size[0].max(size[1]);
        if !tol.is_normal() || size.iter().any(|v| *v <= 2. * tol) {
            return Err(Error::InsufficientPrecision);
        }
        // Each triangle must lie in exactly one of the six support planes.
        // The enclosing constructor separately checks winding and closure.
        let mut corners = [[None; 4]; 2];
        for tri in mesh.triangles() {
            let vertices = points(tri);
            let mut common = 0b11_1111u8;
            for p in vertices {
                let q = local(p);
                let mut mask = 0;
                for d in 0..2 {
                    if (q[d] - lo[d]).abs() <= tol {
                        mask |= 1 << (2 * d);
                    }
                    if (q[d] - hi[d]).abs() <= tol {
                        mask |= 2 << (2 * d);
                    }
                }
                for (cap, y) in [min[1], max[1]].into_iter().enumerate() {
                    if p[1] != y {
                        continue;
                    }
                    if let Some(i) = [0b0101, 0b0110, 0b1010, 0b1001]
                        .iter()
                        .position(|&k| k == mask)
                    {
                        let point = horizontal(p);
                        if corners[cap][i].is_some_and(|old| old != point) {
                            return Err(Error::InvalidShell);
                        }
                        corners[cap][i] = Some(point);
                    }
                    mask |= 16 << cap;
                }
                common &= mask;
            }
            if common.count_ones() != 1 {
                return Err(Error::InvalidShell);
            }
        }
        if corners[0] != corners[1] || corners[0].iter().any(Option::is_none) {
            return Err(Error::InvalidShell);
        }
        let mut projected = [[0.; 2]; 4];
        for (p, corner) in projected.iter_mut().zip(corners[0]) {
            let [x, z] = corner.ok_or(Error::InvalidShell)?;
            *p = horizontal(scale.lattice([x, min[1], z]));
        }
        let y = [scale.lattice(min)[1], scale.lattice(max)[1]];
        Ok(Self {
            corners: projected,
            y,
        })
    }

    pub fn local(&self, [x, y, z]: [usize; 3]) -> Result<Column> {
        let vertices = self.corners.map(|p| difference(p, [x as f64, z as f64]));
        let [a, b, c, d] =
            array::from_fn(|i| Line::new(vertices[i], vertices[(i + 1) % 4], z as f64));
        Ok(Column {
            edges: [a?, b?, c?, d?],
            y: self.y.map(|v| v - y as f64),
        })
    }
}

#[derive(Clone, Copy)]
pub(super) struct Column {
    pub edges: [Line; 4],
    pub y: [f64; 2],
}

impl Column {
    /// The same supporting half-space must contain the entire inverse
    /// trajectory on its fluid side.
    pub fn misses_solid(&self, start: super::Point, end: super::Point, pad: super::Point) -> bool {
        start[1].max(end[1]) + pad[1] < self.y[0]
            || start[1].min(end[1]) - pad[1] > self.y[1]
            || self.edges.iter().any(|line| {
                let margin = line.normal[0].abs() * pad[0] + line.normal[1].abs() * pad[2];
                line.signed(horizontal(start))
                    .min(line.signed(horizontal(end)))
                    > margin
            })
    }

    /// Outside piece i is the part violating side i after clipping to the
    /// previous sides. The pieces are disjoint except on zero-measure cuts.
    pub fn sections(&self, bounds: Bounds) -> Result<([Polygon; 4], Polygon)> {
        let mut remaining = bounds.section();
        let mut wet = [Polygon::default(); 4];
        for (piece, side) in wet.iter_mut().zip(self.edges) {
            *piece = remaining.clip(side, true)?;
            remaining = remaining.clip(side, false)?;
        }
        Ok((wet, remaining))
    }

    /// One open cap connects all lateral pieces. With two open caps
    /// they also need a passage around a side. In the slab, test the union of the four open
    /// exterior half-spaces. They are convex, so a positive-area intersection
    /// connects two pieces. Point contacts cannot join fluid controls.
    pub fn split(&self, bounds: Bounds, cell: usize) -> Result<Option<Split>> {
        let bottom = self.y[0] > bounds.lo[1];
        let top = self.y[1] < bounds.hi[1];
        if bottom && top {
            // The maximum distance from each side is attained at a
            // corner. An exactly flush face does not connect the two
            // layers. A strictly exterior corner certifies a wet path.
            let square = bounds.section();
            let clearance = self
                .edges
                .iter()
                .flat_map(|side| square.points().iter().map(move |&q| side.signed(q)))
                .fold(f64::NEG_INFINITY, f64::max);
            if clearance > ROUND {
                return Ok(None);
            }
            if clearance > 0. || self.y[1] - self.y[0] <= ROUND {
                return Err(Error::UnresolvedCell { cell });
            }
            return Ok(Some(Split {
                cell,
                axis: Axis::Y,
                gap: self.y,
                sides: [1 << 4, 1 << 5],
            }));
        }
        if bottom || top {
            return Ok(None);
        }
        let square = bounds.section();
        let mut polys = [Polygon::default(); 4];
        let mut sets = [0u8; 4];
        for (i, side) in self.edges.iter().enumerate() {
            polys[i] = square.clip(*side, true)?;
            if polys[i].area()? == 0. {
                continue;
            }
            if !square.points().iter().any(|&q| side.signed(q) > ROUND) {
                return Err(Error::UnresolvedCell { cell });
            }
            sets[i] = 1 << i;
            for j in 0..i {
                if sets[j] == 0 || sets[i] == sets[j] {
                    continue;
                }
                let overlap = polys[j].clip(*side, true)?;
                if overlap.area()? == 0. {
                    continue;
                }
                // A tiny numerical overlap at a grazing tip must not
                // connect two pockets. Require an interior witness that
                // lies strictly beyond both supporting planes.
                let points = overlap.points();
                let q = array::from_fn(|d| {
                    points.iter().map(|p| p[d]).sum::<f64>() / points.len() as f64
                });
                if side.signed(q) <= ROUND || self.edges[j].signed(q) <= ROUND {
                    return Err(Error::UnresolvedCell { cell });
                }
                let union = sets[i] | sets[j];
                for s in &mut sets {
                    if *s & union != 0 {
                        *s = union;
                    }
                }
            }
        }
        let mut groups = [0u8; 2];
        for &s in &sets {
            if s != 0 && !groups.contains(&s) {
                let next = groups
                    .iter_mut()
                    .find(|g| **g == 0)
                    .ok_or(Error::UnresolvedCell { cell })?;
                *next = s;
            }
        }
        if groups[1] == 0 {
            return Ok(None);
        }
        // The chosen axis has a strict solid gap between the projected
        // supports. The full interval is needed for common-pose selection.
        for (d, axis) in [Axis::X, Axis::Z].into_iter().enumerate() {
            let ranges = groups.map(|g| {
                let mut range = [f64::INFINITY, f64::NEG_INFINITY];
                for (i, poly) in polys.iter().enumerate() {
                    if g & (1 << i) != 0 {
                        for q in poly.points() {
                            range[0] = range[0].min(q[d]);
                            range[1] = range[1].max(q[d]);
                        }
                    }
                }
                range
            });
            for l in 0..2 {
                let h = 1 - l;
                let gap = [ranges[l][1], ranges[h][0]];
                if gap[1] - gap[0] > ROUND {
                    return Ok(Some(Split {
                        cell,
                        axis,
                        gap,
                        sides: [groups[l], groups[h]],
                    }));
                }
            }
        }
        Err(Error::UnresolvedCell { cell })
    }
}
