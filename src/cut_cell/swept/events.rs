//! Changes of the clipped polygon can only occur at a triangle vertex on
//! a box plane, a box corner on the triangle plane, or two edges meeting.
//! Include all such plane contacts and coplanar edge pairs. Extra roots
//! only split a smooth interval. Missing one can hide a late opening.
mod phase;
use super::motion::{Vertex, cross, dot, harmonic, sub};
use super::raster::Envelope;
use super::{Bounds, Invalid, Point, Result, Triangle, Work};
pub(super) use phase::Gate;
use std::array;

const CAPACITY: usize = 256;
const WIDTH: f64 = 16. * f64::EPSILON;

pub(super) struct Events {
    times: [f64; CAPACITY],
    len: usize,
}

impl Events {
    fn endpoints() -> Self {
        let mut events = Self {
            times: [0.; CAPACITY],
            len: 2,
        };
        events.times[1] = 1.;
        events
    }

    fn sorted(mut self) -> Self {
        self.times[..self.len].sort_unstable_by(f64::total_cmp);
        let mut last = 0;
        for i in 1..self.len {
            if self.times[i] - self.times[last] > WIDTH {
                last += 1;
                self.times[last] = self.times[i];
            }
        }
        self.len = last + 1;
        self
    }

    fn split(&mut self, time: f64) -> Result<()> {
        if !time.is_finite() {
            return Err(Invalid::InsufficientPrecision.into());
        }
        if time > WIDTH && time < 1. - WIDTH {
            *self
                .times
                .get_mut(self.len)
                .ok_or(Invalid::RasterizationLimit)? = time;
            self.len += 1;
        }
        Ok(())
    }

    pub fn times(&self) -> &[f64] {
        &self.times[..self.len]
    }
}

// Every contact is a + b t + (c + d t) sin(θt) + (e + f t)(1−cos(θt)).
// The two factors for edge and normal tests share the same rotation.
// In their product the sin² and (1−cos)² coefficients agree and the
// sin(1−cos) terms cancel, leaving 2(1−cos). This identity also holds
// for an anisotropic lattice after transforming the physical rotation.
#[derive(Clone, Copy)]
struct Contact([f64; 6]);

impl Contact {
    fn evaluate(self, angle: f64, t: f64) -> (f64, f64) {
        let [a, b, c, d, e, f] = self.0;
        let x = angle * t;
        let (s, h) = harmonic(x);
        // Translation can cancel the first derivative at contact. Then
        // sin(x)-x may be the entire distance to the plane. Keep the
        // cubic term even for roots within a few ulps of the endpoint.
        let initial = b + c * angle;
        let value = if x < 0.1 {
            let y = x * x;
            let remainder = x
                * y
                * (-1. / 6.
                    + y * (1. / 120. + y * (-1. / 5040. + y * (1. / 362880. - y / 39916800.))));
            a + initial * t + c * remainder + d * t * s + (e + f * t) * h
        } else {
            a + b * t + (c + d * t) * s + (e + f * t) * h
        };
        let derivative =
            initial + d * (s + x * (1. - h)) - c * angle * h + f * h + angle * (e + f * t) * s;
        (value, derivative)
    }

    fn roots(self, angle: f64, events: &mut Events, work: &mut Work<'_>) -> Result<()> {
        let [a, b, c, d, e, f] = self.0;
        if self.0.iter().any(|x| !x.is_finite()) {
            return Err(Invalid::InsufficientPrecision.into());
        }
        if angle == 0. {
            work.visit()?;
            if b != 0. && a.abs() < b.abs() {
                events.split(-a / b)?;
            }
            return Ok(());
        }
        if [a, b, c, d, e, f] == [0.; 6] {
            return Ok(());
        }
        let end = self.evaluate(angle, 1.).0;
        if !end.is_finite() {
            return Err(Invalid::InsufficientPrecision.into());
        }
        self.isolate(angle, [0., 1., a, end], events, work)
    }

    fn isolate(
        self,
        angle: f64,
        [a, b, u, v]: [f64; 4],
        events: &mut Events,
        work: &mut Work<'_>,
    ) -> Result<()> {
        work.visit()?;
        let width = b - a;
        // Bound |d²contact/dt²| on this interval. Near grazing contact
        // the bound must shrink with sin(θt) to isolate a cubic root.
        let [_, _, s, x, c, y] = self.0;
        let sine = (b * angle).min(1.);
        let curvature = angle
            * (2. * (x.abs() + y.abs() * sine)
                + angle
                    * (sine * (s + x * a).abs().max((s + x * b).abs())
                        + (c + y * a).abs().max((c + y * b).abs())));
        let bound = curvature * width * width;
        if !bound.is_finite() {
            return Err(Invalid::InsufficientPrecision.into());
        }
        // The chord error is bounded by M Δt²/8. A derivative can
        // differ from the secant slope by at most M Δt/2.
        if u.min(v) > bound / 8. || u.max(v) < -bound / 8. {
            return Ok(());
        }
        if (v - u).abs() > bound / 2. {
            if u == 0. {
                return events.split(a);
            }
            if v == 0. {
                return events.split(b);
            }
            if u.is_sign_positive() == v.is_sign_positive() {
                return Ok(());
            }
            let (mut lo, mut hi) = (a, b);
            let mut t = a - u * width / (v - u);
            for _ in 0..64 {
                let (g, slope) = self.evaluate(angle, t);
                if !g.is_finite() {
                    return Err(Invalid::InsufficientPrecision.into());
                }
                if g == 0. || hi - lo <= WIDTH {
                    return events.split(t);
                }
                if g.is_sign_positive() == u.is_sign_positive() {
                    lo = t
                } else {
                    hi = t
                }
                let next = t - g / slope;
                if (next - t).abs() <= WIDTH {
                    return events.split(t);
                }
                t = if next > lo && next < hi {
                    next
                } else {
                    0.5 * (lo + hi)
                };
            }
            return Err(Invalid::InsufficientPrecision.into());
        }
        let mid = 0.5 * (a + b);
        if width <= WIDTH {
            return events.split(mid);
        }
        let center = self.evaluate(angle, mid).0;
        self.isolate(angle, [a, mid, u, center], events, work)?;
        self.isolate(angle, [mid, b, center, v], events, work)
    }
}

impl Vertex {
    fn difference(self, b: Self) -> Self {
        Self {
            start: sub(self.start, b.start),
            sine: sub(self.sine, b.sine),
            versine: sub(self.versine, b.versine),
        }
    }

    fn offset(self, point: Point) -> Self {
        Self {
            start: sub(self.start, point),
            ..self
        }
    }

    fn cross(self, b: Self) -> Self {
        let xs = cross(self.start, b.sine);
        let ys = cross(self.sine, b.start);
        let xc = cross(self.start, b.versine);
        let yc = cross(self.versine, b.start);
        let ss = cross(self.sine, b.sine);
        Self {
            start: cross(self.start, b.start),
            sine: array::from_fn(|d| xs[d] + ys[d]),
            versine: array::from_fn(|d| xc[d] + yc[d] + 2. * ss[d]),
        }
    }

    fn plane(self, n: Self, shift: Point) -> Contact {
        Contact([
            dot(self.start, n.start),
            dot(shift, n.start),
            dot(self.start, n.sine) + dot(self.sine, n.start),
            dot(shift, n.sine),
            dot(self.start, n.versine) + dot(self.versine, n.start) + 2. * dot(self.sine, n.sine),
            dot(shift, n.versine),
        ])
    }
}

impl Triangle<'_> {
    pub(super) fn events(
        &self,
        bounds: Bounds,
        band: &Envelope,
        work: &mut Work<'_>,
    ) -> Result<Events> {
        let angle = self.motion.angle;
        let shift = self.motion.shift;
        let mut events = Events::endpoints();
        // Maintain angular resolution even for a tiny body turning
        // entirely inside a single voxel without crossing a grid plane.
        let steps = (angle / std::f64::consts::FRAC_PI_4).ceil() as usize;
        if steps >= CAPACITY {
            return Err(Invalid::RasterizationLimit.into());
        }
        for k in 1..steps {
            events.split(k as f64 / steps as f64)?;
        }
        for (i, v) in self.vertices.iter().enumerate() {
            if !band.vertex_owner(i, bounds) {
                continue;
            }
            for (d, &displacement) in shift.iter().enumerate() {
                for plane in [bounds.lo[d], bounds.hi[d]] {
                    Contact([
                        v.start[d] - plane,
                        displacement,
                        v.sine[d],
                        0.,
                        v.versine[d],
                        0.,
                    ])
                    .roots(angle, &mut events, work)?;
                }
            }
        }
        let [x, y, z] = self.vertices;
        let normal = y.difference(x).cross(z.difference(x));
        for bits in 0..8 {
            let corner = array::from_fn(|d| {
                if bits >> d & 1 == 0 {
                    bounds.lo[d]
                } else {
                    bounds.hi[d]
                }
            });
            x.offset(corner)
                .plane(normal, shift)
                .roots(angle, &mut events, work)?;
        }
        for (i, &v) in self.vertices.iter().enumerate() {
            let edge = self.vertices[(i + 1) % 3].difference(v);
            let slope = cross(shift, edge.start);
            let sine = cross(shift, edge.sine);
            let versine = cross(shift, edge.versine);
            for d in 0..3 {
                for bits in 0..4 {
                    let mut corner = bounds.lo;
                    for k in 0..2 {
                        if bits >> k & 1 != 0 {
                            let j = (d + k + 1) % 3;
                            corner[j] = bounds.hi[j];
                        }
                    }
                    if !band.edge_owner(i, corner, d, bounds.hi[d]) {
                        continue;
                    }
                    let terms = v.offset(corner).cross(edge);
                    Contact([
                        terms.start[d],
                        slope[d],
                        terms.sine[d],
                        sine[d],
                        terms.versine[d],
                        versine[d],
                    ])
                    .roots(angle, &mut events, work)?;
                }
            }
        }
        Ok(events.sorted())
    }
}
