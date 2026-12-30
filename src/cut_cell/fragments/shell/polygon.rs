//! Convex clipping at real mesh and box boundaries. A triangle can
//! acquire one vertex at each of six box planes and two PLIC tests.
use super::{Error, Point, Result};
use std::array;

#[derive(Clone, Copy, Default)]
pub(super) struct Polygon {
    vertices: [Point; 11],
    len: usize,
}

impl Polygon {
    pub fn new<const N: usize>(points: [Point; N]) -> Self {
        let mut out = Self::default();
        out.vertices[..N].copy_from_slice(&points);
        out.len = N;
        out
    }

    pub fn points(&self) -> &[Point] {
        &self.vertices[..self.len]
    }

    pub fn empty(&self) -> bool {
        self.len < 3
    }

    pub fn map(mut self, transform: impl Fn(Point) -> Point) -> Self {
        for v in &mut self.vertices[..self.len] {
            *v = transform(*v);
        }
        self
    }

    pub fn triangles(&self) -> impl Iterator<Item = [Point; 3]> + '_ {
        (2..self.len).map(|i| [self.vertices[0], self.vertices[i - 1], self.vertices[i]])
    }

    fn push(&mut self, point: Point) -> Result<()> {
        if self.points().last() != Some(&point) {
            let slot = self
                .vertices
                .get_mut(self.len)
                .ok_or(Error::InsufficientPrecision)?;
            *slot = point;
            self.len += 1;
        }
        Ok(())
    }

    fn clip(self, side: impl Fn(Point) -> f64, axis: Option<(usize, f64)>) -> Result<Self> {
        let mut out = Self::default();
        if self.empty() {
            return Ok(out);
        }
        // Most boxes keep or drop the whole polygon. Repeated points still
        // take the general path, which joins them.
        let points = self.points();
        if points.iter().all(|&p| (f64::MIN..0.).contains(&side(p))) {
            return Ok(out);
        }
        let repeated = (0..self.len).any(|i| points[i] == points[(i + 1) % self.len]);
        if !repeated
            && points
                .iter()
                .all(|&p| (0. ..f64::INFINITY).contains(&side(p)))
        {
            return Ok(self);
        }
        let mut a = self.vertices[self.len - 1];
        let mut sa = side(a);
        for &b in self.points() {
            let sb = side(b);
            if !sb.is_finite() {
                return Err(Error::InsufficientPrecision);
            }
            if (sa < 0. && sb > 0.) || (sa > 0. && sb < 0.) {
                // Interpolate from the closer endpoint. A shared edge
                // gets the same result when traversed in reverse.
                let (p, q, t) = if sa.abs() < sb.abs() || (sa.abs() == sb.abs() && a < b) {
                    (a, b, sa / (sa - sb))
                } else {
                    (b, a, sb / (sb - sa))
                };
                let mut x = array::from_fn(|d| (q[d] - p[d]).mul_add(t, p[d]));
                if let Some((d, k)) = axis {
                    x[d] = k;
                }
                out.push(x)?;
            }
            if sb >= 0. {
                out.push(b)?;
            }
            (a, sa) = (b, sb);
        }
        if out.len > 1 && out.vertices[0] == out.vertices[out.len - 1] {
            out.len -= 1;
        }
        Ok(out)
    }

    pub fn above(self, d: usize, at: f64, direction: f64) -> Result<Self> {
        self.clip(|p| direction * (p[d] - at), Some((d, at)))
    }

    pub fn slab(self, d: usize, low: f64, high: f64) -> Result<Self> {
        self.above(d, low, 1.)?.above(d, high, -1.)
    }

    /// [Self::slab] for a part of a triangle. Most triangles do not reach the
    /// planes, and passing a polygon on costs more than to find that out.
    pub fn slab_of(self, triangle: &[Point; 3], d: usize, low: f64, high: f64) -> Result<Self> {
        if triangle.iter().all(|p| (low..=high).contains(&p[d])) {
            Ok(self)
        } else {
            self.slab(d, low, high)
        }
    }

    pub fn keep(self, side: impl Fn(Point) -> f64) -> Result<Self> {
        self.clip(side, None)
    }

    // A polygon lying entirely in the splitting plane belongs to the
    // positive side once. Independent inclusive clips would count it twice.
    pub fn partition(
        self,
        side: impl Fn(Point) -> f64,
        axis: Option<(usize, f64)>,
    ) -> Result<(Self, Self)> {
        if self.points().iter().all(|&x| side(x) >= 0.) {
            return Ok((self, Self::default()));
        }
        if self.points().iter().all(|&x| side(x) <= 0.) {
            return Ok((Self::default(), self));
        }
        Ok((self.clip(&side, axis)?, self.clip(|p| -side(p), axis)?))
    }
}
