//! For a line parallel to a coordinate axis, an oriented entry and exit
//! contribute the difference of their clipped heights. Projection onto
//! the transverse plane integrates every interval, including reentrance.
//! A box or PLIC cap makes each height piecewise affine. Signed triangle
//! moments then give the exact integral on each piece.
use super::{
    Axis, Bounds, Error, Integral, Point, Polygon, ROUND, Result, Section, Sum, empty, major,
    normal,
};
use std::array;

// Local coordinates [height, u, v] on a unit box. The projection axis
// always follows increasing height, reflecting it for a negative normal.
struct Gate {
    offset: f64,
    u: f64,
    v: f64,
    span: f64,
}

impl Gate {
    fn remaining(&self, [_, u, v]: Point) -> f64 {
        (-self.u).mul_add(u, (-self.v).mul_add(v, self.offset))
    }

    fn full(&self) -> bool {
        self.offset >= self.span + self.u.max(0.) + self.v.max(0.)
    }

    fn empty(&self) -> bool {
        self.offset <= self.u.min(0.) + self.v.min(0.)
    }
}

#[derive(Default)]
struct Moments {
    sums: [Sum; 4],
}

#[derive(Default)]
struct Projection {
    wet: Integral,
    // For an aperture trace the height axis is unit time, independent
    // of the physical coordinate of the stationary face.
    height_moment: f64,
}

impl Moments {
    fn piece(&mut self, polygon: Polygon, sign: f64, gate: Option<&Gate>) -> Result<()> {
        if let Some(gate) = gate {
            let above = polygon.keep(|p| gate.remaining(p))?;
            if gate.span == 0. {
                // Stationary trace. The plane clips the transverse polygon
                // and the accepted points contribute for the entire step.
                self.integrate(above, sign);
                return Ok(());
            }
            // Bound the transition strip before dividing by a possibly
            // tiny projected displacement. The quotient is in [0,1].
            let (full, cut) = above.partition(|p| gate.remaining(p) - gate.span * p[0], None)?;
            self.integrate(full, sign);
            self.integrate(
                cut.map(|p| [(gate.remaining(p) / gate.span).clamp(0., 1.), p[1], p[2]]),
                sign,
            );
        } else {
            self.integrate(polygon, sign);
        }
        Ok(())
    }

    fn integrate(&mut self, polygon: Polygon, sign: f64) {
        for triangle in polygon.triangles() {
            let [a, b, c] = triangle;
            let area = 0.5 * sign * normal(triangle)[0];
            let height = a[0] + b[0] + c[0];
            self.sums[0].add(area * (height / 3.));
            // Mean product of two affine fields on a triangle is
            // ((sum f)(sum g) + sum(f g))/12. Along the projection
            // direction the first moment is half the squared height.
            for d in 0..3 {
                let product =
                    (a[d] + b[d] + c[d]) * height + a[d] * a[0] + b[d] * b[0] + c[d] * c[0];
                self.sums[d + 1].add(area * (product / if d == 0 { 24. } else { 12. }));
            }
        }
    }

    fn finish(
        self,
        bounds: Bounds,
        d: usize,
        at: Option<f64>,
        direction: f64,
        plic: bool,
    ) -> Result<Projection> {
        let [mut value, h, u, v] = self.sums.map(Sum::value);
        let mut first = [h, u, v];
        if !(-ROUND..=1. + ROUND).contains(&value)
            || first
                .iter()
                .any(|&m| !m.is_finite() || m < -ROUND || m > value + ROUND)
        {
            return Err(Error::InsufficientPrecision);
        }
        // Match the static aperture convention at exact wet/dry limits.
        // A PLIC plane may deliberately select a tiny positive phase.
        if value <= 0. || (!plic && value <= ROUND) {
            return Ok(Projection::default());
        }
        if !plic && value >= 1. - ROUND {
            if first.iter().any(|m| (m - 0.5).abs() > ROUND) {
                return Err(Error::InsufficientPrecision);
            }
            value = 1.;
            first = [0.5; 3];
        }
        value = value.min(1.);
        let mut measure = value;
        let mut center = [0.; 3];
        for (j, m) in first.into_iter().enumerate() {
            let i = (j + d) % 3;
            if i == d
                && let Some(plane) = at
            {
                center[i] = plane;
                continue;
            }
            let width = bounds.hi[i] - bounds.lo[i];
            let f = (m / value).clamp(0., 1.);
            center[i] = if i == d && direction < 0. {
                bounds.hi[i] - width * f
            } else {
                bounds.lo[i] + width * f
            };
            measure *= width;
        }
        if !measure.is_normal() {
            // A film of the phase can get thinner than the smallest number.
            // It is dry then, as at exact zero.
            if plic && measure.abs() < f64::MIN_POSITIVE {
                return Ok(Projection::default());
            }
            return Err(Error::InsufficientPrecision);
        }
        Ok(Projection {
            wet: Integral {
                value: measure,
                moment: center.map(|x| x * measure),
            },
            height_moment: measure * (first[0] / value).clamp(0., 1.),
        })
    }
}

impl Section<'_> {
    pub fn volume(&self, bounds: Bounds) -> Result<Integral> {
        if empty(bounds)? {
            return Ok(Integral::default());
        }
        let d = major(array::from_fn(|d| bounds.hi[d] - bounds.lo[d]));
        Ok(self.project(bounds, d, 1., None, None)?.wet)
    }

    pub fn aperture(&self, bounds: Bounds, axis: Axis, at: f64) -> Result<Integral> {
        if empty(bounds)? {
            return Ok(Integral::default());
        }
        let d = axis.index();
        if !(bounds.lo[d]..=bounds.hi[d]).contains(&at) {
            return Err(Error::InsufficientPrecision);
        }
        Ok(self.project(bounds, d, 1., Some(at), None)?.wet)
    }

    /// Integrate n · (x − τ travel) ≤ k over the open face and τ in [0,1].
    /// Travel is signed and in lattice units. The result is an area, before
    /// division by the open aperture. The solid mask is fixed at this pose.
    #[cfg(test)]
    pub fn aperture_trace(
        &self,
        bounds: Bounds,
        axis: Axis,
        at: f64,
        n: Point,
        k: f64,
        travel: Point,
    ) -> Result<f64> {
        let [start, end] = self.aperture_time_moments(bounds, axis, at, n, k, travel)?;
        Ok(start + end)
    }

    /// Integrate n · (x − τ travel) ≤ k over the fixed open face and
    /// τ in [0,1] with weights (1 − τ) and τ respectively. Travel is
    /// signed and in lattice units. A full trace contributes half the
    /// aperture to each. This permits linear interpolation of the solid
    /// mask between the beginning and end of a step.
    pub fn aperture_time_moments(
        &self,
        bounds: Bounds,
        axis: Axis,
        at: f64,
        n: Point,
        k: f64,
        travel: Point,
    ) -> Result<[f64; 2]> {
        if empty(bounds)? {
            return Ok([0.; 2]);
        }
        let d = axis.index();
        let scale = n[major(n)].abs();
        if !(bounds.lo[d]..=bounds.hi[d]).contains(&at)
            || !scale.is_normal()
            || !k.is_finite()
            || n.iter().chain(&travel).any(|x| !x.is_finite())
        {
            return Err(Error::InsufficientPrecision);
        }
        // Keep just the exponent. Scaling by this power of two preserves
        // a one-ulp gap between k and a nearly coincident face until the
        // subtraction, even if the entire step spans only a few ulps.
        let scale = f64::from_bits(scale.to_bits() & f64::INFINITY.to_bits());
        let n = n.map(|x| x / scale);
        let mut offset = Sum::default();
        offset.add(k / scale);
        let mut advance = Sum::default();
        for (j, &a) in n.iter().enumerate() {
            let x = if j == d { at } else { bounds.lo[j] };
            let p = a * travel[j];
            advance.add(p);
            advance.add(a.mul_add(travel[j], -p));
            offset.add(-a * x);
            offset.add((-a).mul_add(x, a * x));
        }
        let change = advance.value();
        let start = offset.value();
        if !change.is_finite() || !start.is_finite() {
            return Err(Error::InsufficientPrecision);
        }
        let transverse = |i: usize| n[i] * (bounds.hi[i] - bounds.lo[i]);
        let u = transverse((d + 1) % 3);
        let v = transverse((d + 2) % 3);
        // Reverse time for positive advance. In either direction the
        // accepted duration is the clipped height of an affine function.
        let norm = change.abs().max(start.abs()).max(u.abs()).max(v.abs());
        if norm == 0. {
            return Ok([0.5 * self.aperture(bounds, axis, at)?.value; 2]);
        }
        let gate = Gate {
            offset: start / norm + change.max(0.) / norm,
            u: u / norm,
            v: v / norm,
            span: change.abs() / norm,
        };
        if gate.full() {
            return Ok([0.5 * self.aperture(bounds, axis, at)?.value; 2]);
        }
        if gate.empty() {
            return Ok([0.; 2]);
        }
        let projection = self.project(bounds, d, 1., Some(at), Some(gate))?;
        let h = projection.height_moment;
        let complement = projection.wet.value - h;
        Ok(if change > 0. {
            [h, complement]
        } else {
            [complement, h]
        })
    }

    /// Wet volume under n · x ≤ k in cell-local lattice coordinates.
    pub fn clip_volume(&self, bounds: Bounds, n: Point, k: f64) -> Result<f64> {
        if empty(bounds)? {
            return Ok(0.);
        }
        let scale = n[major(n)].abs();
        if !scale.is_normal() || !k.is_finite() || n.iter().any(|x| !x.is_finite()) {
            return Err(Error::InsufficientPrecision);
        }
        let n = n.map(|x| x / scale);
        let k = k / scale;
        if k <= -3. {
            return Ok(0.);
        }
        if k >= 3. {
            return Ok(self.volume(bounds)?.value);
        }
        let spans = array::from_fn(|i| n[i] * (bounds.hi[i] - bounds.lo[i]));
        let d = major(spans);
        let basis = spans[d].abs();
        if !basis.is_normal() {
            return Err(Error::InsufficientPrecision);
        }
        let direction = spans[d].signum();
        let mut offset = Sum::default();
        offset.add(k);
        for (j, &x) in n.iter().enumerate() {
            let base = if j == d && direction < 0. {
                bounds.hi[j]
            } else {
                bounds.lo[j]
            };
            offset.add(-x * base);
        }
        let gate = Gate {
            offset: offset.value() / basis,
            u: spans[(d + 1) % 3] / basis,
            v: spans[(d + 2) % 3] / basis,
            span: 1.,
        };
        if gate.empty() {
            return Ok(0.);
        }
        if gate.full() {
            return Ok(self.volume(bounds)?.value);
        }
        Ok(self
            .project(bounds, d, direction, None, Some(gate))?
            .wet
            .value)
    }

    fn project(
        &self,
        bounds: Bounds,
        d: usize,
        direction: f64,
        at: Option<f64>,
        gate: Option<Gate>,
    ) -> Result<Projection> {
        let e = (d + 1) % 3;
        let f = (d + 2) % 3;
        let (bottom, top) = if direction > 0. {
            (bounds.lo[d], bounds.hi[d])
        } else {
            (bounds.hi[d], bounds.lo[d])
        };
        let base = at.unwrap_or(bottom);
        let mut sums = Moments::default();
        let square = Polygon::new([[1., 0., 0.], [1., 1., 0.], [1., 1., 1.], [1., 0., 1.]]);
        sums.piece(square, 1., gate.as_ref())?;
        let transverse = |x: Point, i: usize| {
            ((x[i] - bounds.lo[i]) / (bounds.hi[i] - bounds.lo[i])).clamp(0., 1.)
        };
        self.visit(bounds, Some((d, base, direction)), |triangle| {
            let projection = normal(triangle)[d];
            if projection == 0. {
                return Ok(());
            }
            // On an aligned blocking wall retain the upper endpoint of a
            // solid interval and exclude its lower endpoint. Both surface
            // orientations then agree that the aperture is blocked.
            if at.is_some() && projection < 0. && triangle.iter().all(|q| q[d] == base) {
                return Ok(());
            }
            let mut poly = Polygon::new(triangle);
            // Classify a face on the original vertices. Trimming a
            // nearly aligned triangle to a small transverse window first
            // can round every remaining vertex onto the aperture plane.
            // A degenerate intersection then acquires a spurious area
            // and can connect two fluid pockets through a solid wall.
            if at.is_some() {
                poly = poly.above(d, base, direction)?;
            }
            for j in [e, f] {
                poly = poly.slab_of(&triangle, j, bounds.lo[j], bounds.hi[j])?;
                if poly.empty() {
                    return Ok(());
                }
            }
            if at.is_none() {
                poly = poly.above(d, base, direction)?;
            }
            if poly.empty() {
                return Ok(());
            }
            let full = |q| [1., transverse(q, e), transverse(q, f)];
            if at.is_some() {
                return sums.piece(poly.map(full), -1., gate.as_ref());
            }
            let (linear, cap) = poly.partition(|q| direction * (top - q[d]), Some((d, top)))?;
            let linear = linear.map(|q| {
                let height = ((q[d] - bottom) / (top - bottom)).clamp(0., 1.);
                [height, transverse(q, e), transverse(q, f)]
            });
            sums.piece(linear, -direction, gate.as_ref())?;
            sums.piece(cap.map(full), -direction, gate.as_ref())
        })?;
        sums.finish(bounds, d, at, direction, gate.is_some())
    }
}
