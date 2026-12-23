//! Additional contacts of a translating line with the vertices of the
//! moving polygon. Work in the local coordinates of the face. The
//! normal component of the phase plane was eliminated at construction.
use super::super::events::{Crossing, Events};
use super::{ApertureSweep, Axis, Front, Point, Result, Window};
use std::array;

impl Front {
    pub(super) fn contacts(
        self,
        sweep: &ApertureSweep,
        window: Window,
        events: &mut Events,
    ) -> Result<()> {
        let bounds = window.bounds;
        let axes = match window.axis {
            Axis::Y => [0, 2],
            Axis::X => [2, 1],
            Axis::Z => [0, 1],
        };
        let d = window.axis.index();
        let h = sweep.grid().spacing();
        let origin = sweep.grid().origin();
        let base: Point = window.p.map(|i| i as f64);
        let shift = sweep.displacement_m;
        let angle = sweep.angle_rad;
        let limits = |i: usize| [bounds.lo[i], bounds.hi[i]];
        let [u, v] = axes;
        let fixed = |x: f64, y: f64, speed: f64, knots: &mut Events| -> Result<()> {
            let value = self.n[u] * x + self.n[v] * y - self.offset;
            let rate = self.n[v] * speed - self.rate;
            if rate != 0.
                && value != 0.
                && value.is_sign_positive() != rate.is_sign_positive()
                && value.abs() < rate.abs()
            {
                knots.push(-value / rate)?;
            }
            Ok(())
        };
        // A fixed window corner or the intersection of a moving cap
        // with one of the two vertical boundaries.
        for x in limits(u) {
            for y in limits(v) {
                fixed(x, y, 0., events)?;
            }
            if d != 1 {
                for y in sweep.start.y {
                    fixed(x, y - base[1], shift[1] / h[1], events)?;
                }
            }
        }

        for (i, [x, z]) in sweep.start.corners.into_iter().enumerate() {
            let rx = origin[0] + h[0] * x - sweep.pivot_m[0];
            let rz = origin[2] + h[2] * z - sweep.pivot_m[2];
            // A horizontal slice of the prism can retain an entire
            // original corner. Vertical sections have no such vertices.
            if d == 1 {
                let nx = self.n[0] / h[0];
                let nz = self.n[2] / h[2];
                events.crossing(
                    Crossing {
                        initial: self.n[0] * (x - base[0]) + self.n[2] * (z - base[2])
                            - self.offset,
                        linear: nx * shift[0] + nz * shift[2] - self.rate,
                        cos: [nx * rx + nz * rz, 0.],
                        sin: [nx * rz - nz * rx, 0.],
                        angle,
                    },
                    false,
                )?;
            }
            let [a, b] = sweep.start.corners[(i + 1) % 4];
            let nx = (b - z) * h[2];
            let nz = (x - a) * h[0];
            // At a crossing, the phase line meets a moving prism side
            // on one fixed edge (or on a moving cap). The point q where
            // the phase line meets this edge is affine in time. Multiply
            // the entire signed distance by n[free] to avoid a division
            // at a nearly parallel intersection.
            let mut edge = |free: usize, fixed: usize, c: f64, rate: f64| -> Result<()> {
                let weight = self.n[free];
                if weight == 0. {
                    return Ok(());
                }
                let mut q = [0.; 3];
                let mut velocity = [0.; 3];
                q[d] = weight * window.at;
                q[fixed] = weight * c;
                q[free] = self.offset - self.n[fixed] * c;
                velocity[free] = self.rate - self.n[fixed] * rate;
                let delta: Point = array::from_fn(|j| h[j] * velocity[j] - weight * shift[j]);
                let dx = (q[0] - weight * (x - base[0])) * h[0];
                let dz = (q[2] - weight * (z - base[2])) * h[2];
                let px = dx + weight * rx;
                let pz = dz + weight * rz;
                let linear = nx * delta[0] + nz * delta[2];
                events.crossing(
                    Crossing {
                        initial: nx * dx + nz * dz,
                        linear,
                        cos: [nx * px + nz * pz, linear],
                        sin: [nz * px - nx * pz, nz * delta[0] - nx * delta[2]],
                        angle,
                    },
                    false,
                )
            };
            for bound in limits(v) {
                edge(u, v, bound, 0.)?;
            }
            if d == 1 {
                for bound in limits(u) {
                    edge(v, u, bound, 0.)?;
                }
            } else {
                for y in sweep.start.y {
                    edge(u, 1, y - base[1], shift[1] / h[1])?;
                }
            }
        }
        events.sort();
        Ok(())
    }
}
