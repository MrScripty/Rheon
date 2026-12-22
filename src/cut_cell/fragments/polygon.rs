//! Convex cross sections in the local (x,z) unit square. Every polygon
//! starts as an axis-aligned rectangle and sees at most four blade planes.
use super::{Error, Point, Result};
use crate::cut_cell::{ROUND, grid_incident};
use std::array;

pub(super) type Xz = [f64; 2];

pub(super) fn horizontal([x, _, z]: Point) -> Xz {
    [x, z]
}

pub(super) fn difference(a: Xz, b: Xz) -> Xz {
    [a[0] - b[0], a[1] - b[1]]
}

pub(super) fn interpolate(a: Xz, b: Xz, t: f64) -> Xz {
    array::from_fn(|d| a[d] + (b[d] - a[d]) * t)
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Line {
    pub a: Xz,
    pub b: Xz,
    pub normal: Xz,
    origin_z: f64,
}

impl Line {
    pub fn new(a: Xz, b: Xz, origin_z: f64) -> Result<Self> {
        let [x, z] = difference(b, a);
        let length = x.hypot(z);
        if !length.is_normal() {
            return Err(Error::InsufficientPrecision);
        }
        Ok(Self {
            a,
            b,
            normal: [z / length, -x / length],
            origin_z,
        })
    }

    /// Positive on the fluid side. Use the endpoint coordinates of the
    /// admitted mesh for both the normal and all crossing parameters.
    pub fn signed(self, p: Xz) -> f64 {
        let q = difference(p, self.a);
        let distance = self.normal[0] * q[0] + self.normal[1] * q[1];
        // Match triangle rasterization at an X grid plane. Re-evaluating
        // a snapped corner via a dot product alone can leave a fictitious
        // second wedge with volume much smaller than one ulp of the cell.
        if distance.abs() <= 2. * ROUND
            && p[0].fract() == 0.
            && p[1].fract() == 0.
            && self.a[0] != self.b[0]
        {
            let (a, b) = if (self.a[0] - p[0]).abs() < (self.b[0] - p[0]).abs() {
                (self.a, self.b)
            } else {
                (self.b, self.a)
            };
            let t = (p[0] - a[0]) / (b[0] - a[0]);
            if (0.0..=1.0).contains(&t)
                && grid_incident(self.origin_z + a[1] + t * (b[1] - a[1])) == self.origin_z + p[1]
            {
                return 0.;
            }
        }
        distance
    }

    /// Retain the interval of a segment inside this half-space.
    pub fn constrain(self, a: Xz, b: Xz, t: &mut [f64; 2]) -> bool {
        let (lo, hi) = (self.signed(a), self.signed(b));
        if lo > 0. && hi > 0. {
            return false;
        }
        if lo > 0. {
            t[0] = t[0].max(lo / (lo - hi));
        } else if hi > 0. {
            t[1] = t[1].min(lo / (lo - hi));
        }
        t[0] < t[1]
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Polygon {
    points: [Xz; 8],
    n: usize,
}

impl Polygon {
    pub fn rectangle([x, z]: Xz, [u, v]: Xz) -> Self {
        let mut poly = Self::default();
        if u > x && v > z {
            poly.points[..4].copy_from_slice(&[[x, z], [u, z], [u, v], [x, v]]);
            poly.n = 4;
        }
        poly
    }

    fn push(&mut self, p: Xz) -> Result<()> {
        if self.n > 0 && (self.points[self.n - 1] == p || self.points[0] == p) {
            return Ok(());
        }
        let slot = self
            .points
            .get_mut(self.n)
            .ok_or(Error::InsufficientPrecision)?;
        *slot = p;
        self.n += 1;
        Ok(())
    }

    pub fn points(&self) -> &[Xz] {
        &self.points[..self.n]
    }

    pub fn clip(&self, line: Line, outside: bool) -> Result<Self> {
        let sign = if outside { 1. } else { -1. };
        let mut out = Self::default();
        for i in 0..self.n {
            let a = self.points[i];
            let b = self.points[(i + 1) % self.n];
            let (da, db) = (sign * line.signed(a), sign * line.signed(b));
            if da >= 0. {
                out.push(a)?;
            }
            if (da > 0. && db < 0.) || (da < 0. && db > 0.) {
                out.push(interpolate(a, b, da / (da - db)))?;
            }
        }
        Ok(out)
    }

    pub fn triangles(&self, mut f: impl FnMut([Xz; 3], f64)) -> Result<()> {
        if self.n < 3 {
            return Ok(());
        }
        let a = self.points[0];
        for pair in self.points()[1..].windows(2) {
            let b = difference(pair[0], a);
            let c = difference(pair[1], a);
            let area = 0.5 * (b[0] * c[1] - b[1] * c[0]);
            if area < 0. || !area.is_finite() {
                return Err(Error::InsufficientPrecision);
            }
            if area > 0. {
                f([a, pair[0], pair[1]], area);
            }
        }
        Ok(())
    }

    pub fn area(&self) -> Result<f64> {
        let mut sum = 0.;
        self.triangles(|_, a| sum += a)?;
        Ok(sum)
    }
}
