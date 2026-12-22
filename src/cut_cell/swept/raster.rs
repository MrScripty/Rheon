//! Bound the swept band using the midpoint and an acceleration bound
//! for each vertex. Clip only the original moving triangle at a sample.
use super::motion::{cross, harmonic, sub};
use super::{Bounds, Cell, Invalid, Moments, Point, ROUND, Result, Triangle, Work};
use std::array;

pub(super) struct Envelope {
    low: [Point; 3],
    high: [Point; 3],
}

impl Envelope {
    pub(super) fn touches(&self, b: Bounds) -> bool {
        (0..3).all(|d| {
            self.high.iter().any(|v| v[d] >= b.lo[d]) && self.low.iter().any(|v| v[d] <= b.hi[d])
        })
    }

    pub fn vertex_owner(&self, i: usize, b: Bounds) -> bool {
        (0..3).all(|d| self.high[i][d] >= b.lo[d] && self.low[i][d] <= b.hi[d])
    }

    pub fn edge_owner(&self, i: usize, corner: Point, axis: usize, end: f64) -> bool {
        let j = (i + 1) % 3;
        (0..3).all(|d| {
            self.high[i][d].max(self.high[j][d]) >= corner[d]
                && self.low[i][d].min(self.low[j][d]) <= if d == axis { end } else { corner[d] }
        })
    }
}

struct Band {
    pad: Point,
    shape: Cell,
    envelope: Envelope,
}

impl Triangle<'_> {
    fn at(&self, origin: Point, t: f64) -> [Point; 3] {
        let (s, c) = harmonic(t * self.motion.angle);
        self.vertices.map(|v| {
            array::from_fn(|d| {
                (v.start[d] - origin[d])
                    + (t * self.motion.shift[d] + s * v.sine[d] + c * v.versine[d])
            })
        })
    }

    pub(super) fn visit_cells(
        &self,
        shape: Cell,
        work: &mut Work<'_>,
        mut emit: impl FnMut(Cell, &Envelope, &mut Work<'_>) -> Result<()>,
    ) -> Result<()> {
        let (mid, band) = self.band(shape)?;
        // Convex combinations of the vertices satisfy the same per-axis
        // bounds. Clip the midpoint triangle against enlarged cells.
        Polygon::triangle(mid).visit(0, [0; 3], &band, work, &mut emit)
    }

    pub(super) fn envelope(&self, shape: Cell) -> Result<Envelope> {
        Ok(self.band(shape)?.1.envelope)
    }

    fn band(&self, shape: Cell) -> Result<([Point; 3], Band)> {
        let mid = self.at([0.; 3], 0.5);
        let angle = self.motion.angle;
        let (s, c) = (0.5 * angle).sin_cos();
        let mut band = Band {
            shape,
            pad: [0.; 3],
            envelope: Envelope {
                low: mid,
                high: mid,
            },
        };
        for (i, v) in self.vertices.iter().enumerate() {
            for (d, &count) in shape.iter().enumerate() {
                let speed = self.motion.shift[d] + angle * (c * v.sine[d] + s * v.versine[d]);
                let acceleration = angle * angle * v.sine[d].hypot(v.versine[d]);
                let pad = 0.5 * speed.abs() + 0.125 * acceleration + 4. * ROUND;
                if !pad.is_finite() || !mid[i][d].is_finite() {
                    return Err(Invalid::InsufficientPrecision.into());
                }
                band.envelope.low[i][d] -= pad;
                band.envelope.high[i][d] += pad;
                if band.envelope.low[i][d] <= 0. || band.envelope.high[i][d] >= count as f64 {
                    return Err(Invalid::ExteriorClearance.into());
                }
                band.pad[d] = band.pad[d].max(pad);
            }
        }
        Ok((mid, band))
    }

    pub(super) fn sample(&self, bounds: Bounds, t: f64, work: &mut Work<'_>) -> Result<Moments> {
        let poly = self.clipped(bounds, t, work)?;
        if poly.len < 3 {
            return Ok([[0.; 4]; 3]);
        }
        Ok(poly.moments(t, sub(bounds.hi, bounds.lo)))
    }

    /// Facet within a fixed box, relative to its lower corner. All
    /// aperture integrals use the same ownership on coplanar walls.
    pub(super) fn clipped(&self, bounds: Bounds, t: f64, work: &mut Work<'_>) -> Result<Polygon> {
        work.visit()?;
        let tri = self.at(bounds.lo, t);
        let size = sub(bounds.hi, bounds.lo);
        let normal = cross(sub(tri[1], tri[0]), sub(tri[2], tri[0]));
        if normal == [0.; 3] || normal.iter().any(|x| !x.is_finite()) {
            return Err(Invalid::InsufficientPrecision.into());
        }
        let mut poly = Polygon::triangle(tri);
        for (d, n) in normal.into_iter().enumerate() {
            let [a, b] = poly.range(d);
            // A facet permanently on a grid plane belongs to the wet
            // side only, as in the endpoint clipping convention.
            if a == b && ((a == 0. && n < 0.) || (a == size[d] && n > 0.)) {
                return Ok(Polygon::default());
            }
            poly = poly.slab(d, [a, b], 0., size[d])?;
            if poly.len < 3 {
                return Ok(Polygon::default());
            }
        }
        Ok(poly)
    }
}

// Each of six half-planes can add at most one vertex to the triangle.
#[derive(Clone, Copy, Default)]
pub(super) struct Polygon {
    vertices: [Point; 9],
    len: usize,
}

impl Polygon {
    fn triangle(vertices: [Point; 3]) -> Self {
        let mut result = Self::default();
        result.vertices[..3].copy_from_slice(&vertices);
        result.len = 3;
        result
    }

    fn visit(
        self,
        d: usize,
        mut cell: Cell,
        band: &Band,
        work: &mut Work<'_>,
        emit: &mut impl FnMut(Cell, &Envelope, &mut Work<'_>) -> Result<()>,
    ) -> Result<()> {
        let pad = band.pad[d];
        let [low, high] = self.range(d);
        let first = (low - pad).floor() as usize;
        let last = ((high + pad).floor() as usize).min(band.shape[d] - 1);
        for k in first..=last {
            work.visit()?;
            let piece = self.slab(d, [low, high], k as f64 - pad, (k + 1) as f64 + pad)?;
            if piece.len < 3 {
                continue;
            }
            cell[d] = k;
            if d == 2 {
                emit(cell, &band.envelope, work)?;
            } else {
                piece.visit(d + 1, cell, band, work, emit)?;
            }
        }
        Ok(())
    }

    pub(super) fn points(&self) -> &[Point] {
        &self.vertices[..self.len]
    }

    fn range(&self, d: usize) -> [f64; 2] {
        let a = self.vertices[0][d];
        self.points()
            .iter()
            .fold([a, a], |[lo, hi], v| [lo.min(v[d]), hi.max(v[d])])
    }

    fn push(&mut self, p: Point) -> Result<()> {
        if self.len > 0 && (self.vertices[self.len - 1] == p || self.vertices[0] == p) {
            return Ok(());
        }
        *self
            .vertices
            .get_mut(self.len)
            .ok_or(Invalid::InsufficientPrecision)? = p;
        self.len += 1;
        Ok(())
    }

    fn clip(&self, d: usize, plane: f64, above: bool) -> Result<Self> {
        let mut out = Self::default();
        let mut a = self.vertices[self.len - 1];
        for &b in self.points() {
            if (a[d] < plane && plane < b[d]) || (b[d] < plane && plane < a[d]) {
                let (x, y) = if (a[d] - plane).abs() < (b[d] - plane).abs()
                    || ((a[d] - plane).abs() == (b[d] - plane).abs() && a[d] < b[d])
                {
                    (a, b)
                } else {
                    (b, a)
                };
                let t = (plane - x[d]) / (y[d] - x[d]);
                let mut v = array::from_fn(|j| x[j] + t * (y[j] - x[j]));
                v[d] = plane;
                out.push(v)?;
            }
            if b[d] == plane || (b[d] > plane) == above {
                out.push(b)?;
            }
            a = b;
        }
        Ok(out)
    }

    fn slab(mut self, d: usize, [a, b]: [f64; 2], lo: f64, hi: f64) -> Result<Self> {
        if b < lo || a > hi {
            self.len = 0;
            return Ok(self);
        }
        if a < lo {
            self = self.clip(d, lo, true)?;
        }
        if self.len >= 3 && b > hi {
            self = self.clip(d, hi, false)?;
        }
        Ok(self)
    }

    fn moments(&self, t: f64, size: Point) -> Moments {
        let mut out = [[0.; 4]; 3];
        let a = self.vertices[0];
        for edge in self.points()[1..].windows(2) {
            let area = cross(sub(edge[0], a), sub(edge[1], a));
            let center: Point =
                array::from_fn(|d| (a[d] + edge[0][d] + edge[1][d]) / 3. - 0.5 * size[d]);
            for (d, m) in out.iter_mut().enumerate() {
                let projected = 0.5 * area[d];
                m[0] += projected;
                m[1] += projected * center[(d + 1) % 3];
                m[2] += projected * center[(d + 2) % 3];
                m[3] += projected * (t - 0.5);
            }
        }
        out
    }
}
