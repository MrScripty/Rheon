//! Knot times for changes of the polygon or interval defining a face.
//! A prism vertex can cross a fixed face plane, or a face corner can
//! cross a moving side. The caps move linearly. Between these events
//! the clipping pattern is constant.
use super::{ApertureSweep, Error, Result, Window};
use crate::Axis;

pub(super) struct Events {
    times: [f64; 128],
    count: usize,
    work: usize,
}

/// Signed distance expressed relative to the initial orientation. A moving
/// support evaluated at a fixed point also has terms in s sin and s cos.
pub(super) struct Crossing {
    pub(super) initial: f64,
    pub(super) linear: f64,
    pub(super) cos: [f64; 2],
    pub(super) sin: [f64; 2],
    pub(super) angle: f64,
}

impl Crossing {
    fn sample(&self, s: f64) -> (f64, f64) {
        let (u, v) = (0.5 * self.angle * s).sin_cos();
        let ds = 2. * u * v;
        let dc = -2. * u * u;
        let a = self.cos[0] + s * self.cos[1];
        let b = self.sin[0] + s * self.sin[1];
        let value = self.initial + s * self.linear + a * dc + b * ds;
        let derivative = self.linear
            + self.cos[1] * dc
            + self.sin[1] * ds
            + self.angle * (b * (1. + dc) - a * ds);
        (value, derivative)
    }

    fn curvature(&self) -> f64 {
        let c = self.cos[1].abs() + self.sin[1].abs();
        let a = self.angle.abs();
        a * (a * (self.cos[0].abs() + self.sin[0].abs() + c) + 2. * c)
    }

    // Safeguarded Newton on an interval with a certified derivative sign.
    fn root(&self, mut l: f64, mut r: f64, a: f64, b: f64) -> Result<f64> {
        let mut x = l + (r - l) * (a / (a - b));
        for _ in 0..56 {
            let (value, slope) = self.sample(x);
            if value == 0. {
                return Ok(x);
            }
            if value.is_sign_positive() == a.is_sign_positive() {
                l = x;
            } else {
                r = x;
            }
            let next = x - value / slope;
            if (next - x).abs() < 8. * f64::EPSILON || r - l < 8. * f64::EPSILON {
                return Ok(x);
            }
            x = if next > l && next < r {
                next
            } else {
                0.5 * (l + r)
            };
        }
        Err(Error::InsufficientPrecision)
    }
}

impl Events {
    pub(super) fn push(&mut self, s: f64) -> Result<()> {
        if !s.is_finite() {
            return Err(Error::InsufficientPrecision);
        }
        if s > 0. && s < 1. {
            *self
                .times
                .get_mut(self.count)
                .ok_or(Error::RasterizationLimit)? = s;
            self.count += 1;
        }
        Ok(())
    }

    pub(super) fn crossing(&mut self, curve: Crossing, ends_on_plane: bool) -> Result<()> {
        let a = curve.initial;
        // The admitted endpoint keeps exact mesh/grid incidences. Rotating
        // again can move an aligned wall a few ulps across the plane and
        // falsely manufacture an interior event just before the stop.
        let b = if ends_on_plane {
            0.
        } else {
            curve.sample(1.).0
        };
        let m = curve.curvature();
        if !(a.is_finite() && b.is_finite() && m.is_finite()) {
            return Err(Error::InsufficientPrecision);
        }
        if m == 0. {
            if a != 0. && b != 0. && a.is_sign_positive() != b.is_sign_positive() {
                self.push(a / (a - b))?;
            }
            return Ok(());
        }
        self.isolate(&curve, [0., 1.], [a, b], m, 28)
    }

    // A bound M on |f''| bounds error from the chord by M h²/8. It
    // also bounds the derivative change from the chord slope by M h/2.
    // This finds a pair of crossings even when endpoint signs agree.
    fn isolate(
        &mut self,
        curve: &Crossing,
        [l, r]: [f64; 2],
        [a, b]: [f64; 2],
        curvature: f64,
        depth: u8,
    ) -> Result<()> {
        self.work = self.work.checked_sub(1).ok_or(Error::RasterizationLimit)?;
        let bound = curvature * (r - l) * (r - l) * 0.125;
        if a.min(b) > bound || a.max(b) < -bound {
            return Ok(());
        }
        if (a - b).abs() > 4. * bound {
            if a != 0. && b != 0. && a.is_sign_positive() != b.is_sign_positive() {
                self.push(curve.root(l, r, a, b)?)?;
            }
            return Ok(());
        }
        let mid = 0.5 * (l + r);
        if depth == 0 {
            // An unresolved grazing point is confined to a very small
            // interval. Isolate it explicitly for the adaptive rule.
            self.push(l)?;
            self.push(r)?;
            return Ok(());
        }
        let q = curve.sample(mid).0;
        if q == 0. {
            self.push(mid)?;
        }
        self.isolate(curve, [l, mid], [a, q], curvature, depth - 1)?;
        self.isolate(curve, [mid, r], [q, b], curvature, depth - 1)
    }

    pub(super) fn sort(&mut self) {
        self.times[..self.count].sort_unstable_by(f64::total_cmp);
    }

    pub fn times(&self) -> &[f64] {
        &self.times[..self.count]
    }
}

impl ApertureSweep {
    pub(super) fn events(&self, window: Window) -> Result<Events> {
        let mut knots = Events {
            times: [0.; 128],
            count: 2,
            work: 4096,
        };
        knots.times[1] = 1.;
        let h = self.grid().spacing();
        let origin = self.grid().origin();
        let [tx, ty, tz] = self.displacement_m;
        let [px, _, pz] = self.pivot_m;
        let angle = self.angle_rad;
        let bounds = window.world_lattice();
        if ty != 0. {
            for (cap, finish) in self.start.y.into_iter().zip(self.finish.y) {
                for y in [bounds.lo[1], bounds.hi[1]] {
                    if y > finish.min(cap) && y < finish.max(cap) {
                        knots.push((y - cap) * h[1] / ty)?;
                    }
                }
            }
        }
        let [x0, _, z0] = bounds.lo;
        let [x1, _, z1] = bounds.hi;
        for (i, [x, z]) in self.start.corners.into_iter().enumerate() {
            let rx = origin[0] + x * h[0] - px;
            let rz = origin[2] + z * h[2] - pz;
            let [ex, ez] = self.finish.corners[i];
            // On vertical windows only the normal plane can cut through
            // a corner of the prism. Other events involve a segment end.
            if window.axis != Axis::Z {
                for target in [x0, x1] {
                    knots.crossing(
                        Crossing {
                            initial: (x - target) * h[0],
                            linear: tx,
                            cos: [rx, 0.],
                            sin: [rz, 0.],
                            angle,
                        },
                        target == ex,
                    )?;
                    if x0 == x1 {
                        break;
                    }
                }
            }
            if window.axis != Axis::X {
                for target in [z0, z1] {
                    knots.crossing(
                        Crossing {
                            initial: (z - target) * h[2],
                            linear: tz,
                            cos: [rz, 0.],
                            sin: [-rx, 0.],
                            angle,
                        },
                        target == ez,
                    )?;
                    if z0 == z1 {
                        break;
                    }
                }
            }
            let [u, v] = self.start.corners[(i + 1) % 4];
            let [eu, ev] = self.finish.corners[(i + 1) % 4];
            // Scaling the support normal does not change a crossing.
            let nx = (v - z) * h[2];
            let nz = (x - u) * h[0];
            let linear = -(nx * tx + nz * tz);
            for qx in [x0, x1] {
                for qz in [z0, z1] {
                    let a = origin[0] + qx * h[0] - px;
                    let b = origin[2] + qz * h[2] - pz;
                    knots.crossing(
                        Crossing {
                            initial: ((v - z) * (qx - x) - (u - x) * (qz - z)) * h[0] * h[2],
                            linear,
                            cos: [nx * a + nz * b, linear],
                            sin: [nz * a - nx * b, nx * tz - nz * tx],
                            angle,
                        },
                        (ev - ez) * (qx - ex) == (eu - ex) * (qz - ez),
                    )?;
                    if z0 == z1 {
                        break;
                    }
                }
                if x0 == x1 {
                    break;
                }
            }
        }
        knots.sort();
        Ok(knots)
    }
}
