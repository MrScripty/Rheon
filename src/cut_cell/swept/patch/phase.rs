//! A phase selector can be extruded along the same positive column as
//! the aperture. Subtract its signed wall projection from its integral
//! on the far rectangle. At each sample the two projections share the
//! clipped triangle, including the convention for coplanar solid walls.
use super::super::{
    AperturePlane,
    events::Gate,
    integrate::interval,
    motion::{cross, dot, sub},
};
use super::{
    Column, Invalid, Output, Patch, PatchSweep, Point, ROUND, Result, Sum, Work, aperture,
};

impl Gate {
    // Rectangle coordinates are local to the low corner of the column.
    // A translating line clips a quadratic fraction between corner events.
    fn rectangle_fraction(self, size: Point, d: usize) -> Result<f64> {
        let e = (d + 1) % 3;
        let f = (d + 2) % 3;
        let u = size[e] * self.n[e];
        let v = size[f] * self.n[f];
        let events = self.rectangle(size)?;
        let mut result = Sum::default();
        for span in events.times().windows(2) {
            let [[value]] = interval([span[0], span[1]], 0., |t| {
                let k = self.offset + t * self.rate;
                let a = AperturePlane::triangle_fraction([-k, u - k, u + v - k]);
                let b = AperturePlane::triangle_fraction([-k, v - k, u + v - k]);
                Ok([[0.5 * (a + b)]])
            })?;
            result.add(value);
        }
        Ok(result.value())
    }

    fn project(self, vertices: &[Point], d: usize, t: f64) -> [f64; 2] {
        if vertices.len() < 3 {
            return [0.; 2];
        }
        let k = self.offset + t * self.rate;
        let distance = |p| dot(p, self.n) - k;
        let a = vertices[0];
        let mut selected = 0.;
        let mut all = 0.;
        for edge in vertices[1..].windows(2) {
            let b = edge[0];
            let c = edge[1];
            let area = 0.5 * cross(sub(b, a), sub(c, a))[d];
            let fraction = AperturePlane::triangle_fraction([a, b, c].map(distance));
            selected += area * fraction;
            all += area;
        }
        [selected, all]
    }
}

impl PatchSweep<'_> {
    /// Mean areas [selected phase, all fluid] in m². Integrate the
    /// moving phase and the open portion at the same normalized time.
    #[cfg(test)]
    pub(crate) fn phase(
        &mut self,
        patch: Patch,
        plane: AperturePlane,
        cancelled: impl FnMut() -> bool,
    ) -> Output<[f64; 2]> {
        let mut left = self.remaining;
        let result = self.phase_within(patch, plane, &mut left, cancelled);
        self.remaining = left;
        result
    }

    /// Mean areas [selected phase, all fluid] in m². Integrate the
    /// moving phase and the open portion at the same normalized time.
    /// Take the visits from `left`, which starts at [Self::remaining].
    pub(crate) fn phase_within(
        &self,
        patch: Patch,
        plane: AperturePlane,
        left: &mut usize,
        mut cancelled: impl FnMut() -> bool,
    ) -> Output<[f64; 2]> {
        let mut work = Work {
            remaining: *left,
            cancelled: &mut cancelled,
        };
        let result = self.integrate_phase(patch, plane, &mut work);
        *left = work.remaining;
        Ok(result?)
    }

    fn integrate_phase(
        &self,
        patch: Patch,
        plane: AperturePlane,
        work: &mut Work<'_>,
    ) -> Result<[f64; 2]> {
        work.poll()?;
        work.visit()?;
        let (n, offset, rate) = plane.transverse(patch.axis)?;
        let gate = Gate {
            n,
            offset: offset - dot(n, patch.lo),
            rate,
        };
        let grid = self.poses[0].geometry();
        let column = Column::new(grid, patch)?;
        let d = column.d;
        let e = (d + 1) % 3;
        let f = (d + 2) % 3;
        let size = sub(column.bounds.hi, column.bounds.lo);
        if size[e] <= 0. || size[f] <= 0. {
            return Ok([0.; 2]);
        }
        let area = size[e] * size[f];
        if !area.is_normal() || !gate.offset.is_finite() {
            return Err(Invalid::InsufficientPrecision.into());
        }
        let selected = gate.rectangle_fraction(size, d)?;
        let mut wall = [Sum::default(); 2];
        self.visit(&column, work, |part, body, work| {
            // Each half of a rotation starts at the nearer endpoint.
            // Advance the PLIC plane in the same local time, including
            // the negative time direction of the second half.
            let local = Gate {
                offset: gate.offset + part.start * gate.rate,
                rate: part.span * gate.rate,
                n,
            };
            part.triangles(&column, body, work, |tri, band, work| {
                let events = tri.phase_events(column.bounds, band, local, work)?;
                for pair in events.times().windows(2) {
                    let [values] = interval([pair[0], pair[1]], tri.motion.angle, |t| {
                        let polygon = tri.clipped(column.bounds, t, work)?;
                        Ok([local.project(polygon.points(), d, t)])
                    })?;
                    for (sum, value) in wall.iter_mut().zip(values) {
                        sum.add(part.span.abs() * value);
                    }
                }
                Ok(())
            })
        })?;
        let [phase_wall, wet_wall] = wall.map(Sum::value);
        let wet = aperture([1. - wet_wall / area, 0., 0., 0.])?[0];
        let phase = selected - phase_wall / area;
        if !(-16. * ROUND..=wet + 16. * ROUND).contains(&phase) {
            return Err(Invalid::InsufficientPrecision.into());
        }
        // Keep resolved tiny phase volumes even when the other material
        // occupies almost all the available aperture.
        let h = grid.spacing();
        let full = h[e] * h[f] * area;
        if !full.is_normal() || (wet > 0. && !(full * wet).is_normal()) {
            return Err(Invalid::InsufficientPrecision.into());
        }
        Ok([full * phase.clamp(0., wet), full * wet])
    }
}
