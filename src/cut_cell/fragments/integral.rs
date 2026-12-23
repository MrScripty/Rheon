//! Volume, Cartesian aperture and wall moments in local cell coordinates.
//! A vertical extrusion turns every wet piece into a polygon times a
//! height interval. Integrate these pieces directly to retain thin wedges.
use super::polygon::{Line, Polygon, Xz, difference, interpolate};
use super::prism::Column;
use super::{Axis, Bounds, Point, Result};
use std::array;

#[derive(Clone, Copy, Default)]
pub(super) struct Integral {
    pub value: f64,
    pub(super) moment: Point,
}

impl Integral {
    fn add(&mut self, value: f64, center: Point) {
        self.value += value;
        for (m, x) in self.moment.iter_mut().zip(center) {
            *m += value * x;
        }
    }

    pub fn center(self) -> Point {
        if self.value == 0. {
            [0.5; 3]
        } else {
            self.moment.map(|m| m / self.value)
        }
    }

    fn polygon(&mut self, poly: &Polygon, y: f64, height: f64) -> Result<()> {
        poly.triangles(|[a, b, c], area| {
            self.add(
                area * height,
                [(a[0] + b[0] + c[0]) / 3., y, (a[1] + b[1] + c[1]) / 3.],
            );
        })
    }

    fn strip(&mut self, a: Xz, b: Xz, lo: f64, hi: f64) {
        let [dx, dz] = difference(b, a);
        let [x, z] = interpolate(a, b, 0.5);
        self.add(dx.hypot(dz) * (hi - lo), [x, 0.5 * (lo + hi), z]);
    }
}

impl Column {
    /// Visit open bands above and below the caps, then the wet prisms
    /// within the body height. A clipped half may contain no fluid.
    pub(super) fn prisms(
        &self,
        bounds: Bounds,
        mut visit: impl FnMut(&Polygon, f64, f64) -> Result<()>,
    ) -> Result<()> {
        let (lo, hi) = (bounds.lo[1], bounds.hi[1]);
        let [a, b] = self.y.map(|y| y.clamp(lo, hi));
        let full = bounds.section();
        if lo < a {
            visit(&full, lo, a)?;
        }
        if b < hi {
            visit(&full, b, hi)?;
        }
        if a < b {
            for poly in &self.sections(bounds)?.0 {
                visit(poly, a, b)?;
            }
        }
        Ok(())
    }

    pub(super) fn volume(&self, bounds: Bounds) -> Result<Integral> {
        let mut out = Integral::default();
        self.prisms(bounds, |poly, a, b| out.polygon(poly, 0.5 * (a + b), b - a))?;
        Ok(out)
    }

    /// Evaluate a plane through a box. Coordinate-axis planes include
    /// aligned blocked surfaces, including the horizontal caps.
    pub(super) fn aperture(&self, bounds: Bounds, axis: Axis, at: f64) -> Result<Integral> {
        let mut out = Integral::default();
        if (0..3).any(|d| bounds.lo[d] >= bounds.hi[d]) {
            return Ok(out);
        }
        if axis == Axis::Y {
            if at < self.y[0] || at > self.y[1] {
                out.polygon(&bounds.section(), at, 1.)?;
            } else {
                for poly in &self.sections(bounds)?.0 {
                    out.polygon(poly, at, 1.)?;
                }
            }
            return Ok(out);
        }
        self.strips(bounds, axis, at, |a, b, lo, hi| out.strip(a, b, lo, hi));
        Ok(out)
    }

    /// Rectangular wet pieces of a vertical aperture. The horizontal
    /// coordinate runs from a to b in the XZ plane.
    pub(super) fn strips(
        &self,
        bounds: Bounds,
        axis: Axis,
        at: f64,
        mut strip: impl FnMut(Xz, Xz, f64, f64),
    ) {
        debug_assert!(axis != Axis::Y);
        let edge = |p: Point| {
            if axis == Axis::X {
                [at, p[2]]
            } else {
                [p[0], at]
            }
        };
        let (a, b) = (edge(bounds.lo), edge(bounds.hi));
        let (lo, hi) = (bounds.lo[1], bounds.hi[1]);
        let [bottom, top] = self.y.map(|y| y.clamp(lo, hi));
        let mut solid = [0., 1.];
        if bottom < top && self.edges.iter().all(|e| e.constrain(a, b, &mut solid)) {
            strip(a, b, lo, bottom);
            strip(a, b, top, hi);
            strip(a, interpolate(a, b, solid[0]), bottom, top);
            strip(interpolate(a, b, solid[1]), b, bottom, top);
        } else {
            strip(a, b, lo, hi);
        }
    }

    /// Integrate one line or cap at a time, with the wall normal pointing
    /// toward its wet owner. Adjacent coplanar mesh triangles share a plane.
    pub(super) fn walls(
        &self,
        bounds: Bounds,
        mut emit: impl FnMut(Point, Integral) -> Result<()>,
    ) -> Result<()> {
        let [lo, hi] = self.y.map(|y| y.clamp(bounds.lo[1], bounds.hi[1]));
        if hi > lo {
            for edge in self.edges {
                if let Some((a, b)) = wall_interval(edge, bounds) {
                    let mut surface = Integral::default();
                    surface.strip(a, b, lo, hi);
                    emit([edge.normal[0], 0., edge.normal[1]], surface)?;
                }
            }
        }
        for (y, sign) in [(self.y[0], -1.), (self.y[1], 1.)] {
            if y < bounds.lo[1]
                || y > bounds.hi[1]
                || (y == bounds.lo[1] && sign < 0.)
                || (y == bounds.hi[1] && sign > 0.)
            {
                continue;
            }
            let mut surface = Integral::default();
            surface.polygon(&self.sections(bounds)?.1, y, 1.)?;
            if surface.value > 0. {
                emit([0., sign, 0.], surface)?;
            }
        }
        Ok(())
    }
}

fn wall_interval(edge: Line, bounds: Bounds) -> Option<(Xz, Xz)> {
    let delta = difference(edge.b, edge.a);
    let (mut low, mut high) = (0f64, 1f64);
    for (i, d) in [0, 2].into_iter().enumerate() {
        let (lo, hi) = (bounds.lo[d], bounds.hi[d]);
        if delta[i] == 0. {
            let x = edge.a[i];
            if x < lo
                || x > hi
                || (x == lo && edge.normal[i] < 0.)
                || (x == hi && edge.normal[i] > 0.)
            {
                return None;
            }
        } else {
            let a = (lo - edge.a[i]) / delta[i];
            let b = (hi - edge.a[i]) / delta[i];
            low = low.max(a.min(b));
            high = high.min(a.max(b));
        }
    }
    if high <= low {
        return None;
    }
    let point = |t: f64| array::from_fn(|i| delta[i].mul_add(t, edge.a[i]));
    Some((point(low), point(high)))
}
