//! Motion of the fluid in one box.
use super::{
    fields::{Fields, Joint},
    grid::{End, PAD, Shape},
};
use crate::{parallel::for_each_row_of, voxel_material::MAX_VOXEL_AXIS_CELLS};

/// Rows of the faces of axis `d`, as position in the plane and in the field.
fn face_rows(s: Shape, d: usize, k: usize, mut f: impl FnMut(usize, usize, usize)) {
    if k < PAD || k >= PAD + s.n[2] + usize::from(d == 2) {
        return;
    }
    for j in 0..s.n[1] + usize::from(d == 1) {
        let local = PAD + s.m[0] * (j + PAD);
        f(local, local + k * s.stride[2], s.n[0] + usize::from(d == 0));
    }
}

impl Joint {
    /// What each of the four faces sees of the values in the cells behind them.
    /// Their mean is exact to a higher order than each value, but the cells can
    /// not even out their differences when a body leaves only thin parts of
    /// them. The flow through all four faces only depends on the mean.
    pub(super) fn seen(&self, v: impl Fn(usize) -> f64) -> [f64; 4] {
        seen(&self.share, self.apart, self.cells.map(v))
    }
}

pub(super) fn seen(share: &[f64; 4], apart: f64, v: [f64; 4]) -> [f64; 4] {
    let mean: f64 = (0..4).map(|k| share[k] * v[k]).sum();
    v.map(|v| mean + apart * (v - mean))
}

impl Fields {
    pub(super) fn set_flows(&mut self) {
        let s = self.patch.shape;
        for d in 0..3 {
            let mut flow = std::mem::take(&mut self.flow[d]);
            let (u, open) = (&self.u[d], &self.open[d]);
            for_each_row_of(&mut flow, s.plane(), |k, plane| {
                for (j, row) in plane.chunks_mut(s.m[0]).enumerate() {
                    let at = k * s.plane() + j * s.m[0];
                    let n = row.len();
                    let solid = self.solid(d, j, k);
                    for ((v, u), a) in row.iter_mut().zip(&u[at..at + n]).zip(&open[at..at + n]) {
                        *v = (u - solid) * a;
                    }
                }
            });
            self.flow[d] = flow;
        }
    }

    /// Inflow of each cell as volume per time.
    pub(super) fn net_flow(&self, out: &mut [f64]) {
        let s = self.patch.shape;
        let area = self.patch.h.powi(2);
        for_each_row_of(out, s.plane(), |k, plane| {
            if k < PAD || k >= PAD + s.n[2] {
                return;
            }
            for j in 0..s.n[1] {
                let local = PAD + s.m[0] * (j + PAD);
                let q = local + k * s.stride[2];
                let n = s.n[0];
                let row = |d: usize, o: usize| &self.flow[d][q + o..][..n];
                let (x0, x1) = (row(0, 0), row(0, 1));
                let (y0, y1) = (row(1, 0), row(1, s.stride[1]));
                let (z0, z1) = (row(2, 0), row(2, s.stride[2]));
                for (i, v) in plane[local..local + n].iter_mut().enumerate() {
                    *v = area * (x0[i] - x1[i] + y0[i] - y1[i] + z0[i] - z1[i]);
                }
            }
        });
    }

    /// Largest sum of the speeds along the axes, in cells per time.
    pub(super) fn rate(&self) -> f64 {
        let s = self.patch.shape;
        let planes = crate::parallel::map_costly(s.n[2], |k| {
            let mut most = 0f64;
            for j in 0..s.n[1] {
                let q = s.cell([0, j, k]);
                for q in q..q + s.n[0] {
                    let sum: f64 = (0..3)
                        .map(|d| {
                            self.flow[d][q]
                                .abs()
                                .max(self.flow[d][q + s.stride[d]].abs())
                        })
                        .sum();
                    most = most.max(sum + 6. * self.nu[q] / self.patch.h);
                }
            }
            most
        });
        planes.into_iter().fold(0., f64::max) / self.patch.h
    }

    /// Correct the speeds by the differences of a pressure inside of the box.
    pub(super) fn push(&mut self, phi: &[f64]) {
        let s = self.patch.shape;
        for d in 0..3 {
            let give = &self.give[d];
            let ends = self.patch.ends[d];
            let t = s.stride[d];
            let r = 1. / self.patch.h;
            for_each_row_of(&mut self.u[d], s.plane(), |k, plane| {
                face_rows(s, d, k, |local, q, n| {
                    let (mut a, mut b) = (0, n);
                    let c = match d {
                        1 => (local / s.m[0] - PAD, s.n[1]),
                        _ => (k - PAD, s.n[2]),
                    };
                    if d == 0 {
                        a = usize::from(ends[0] == End::Parent);
                        b = n - usize::from(ends[1] == End::Parent);
                    } else if (c.0 == 0 && ends[0] == End::Parent)
                        || (c.0 == c.1 && ends[1] == End::Parent)
                    {
                        return;
                    }
                    let out = &mut plane[local..local + n];
                    let (g, p, m) = (&give[q..][..n], &phi[q..][..n], &phi[q - t..][..n]);
                    for i in a..b {
                        out[i] += r * g[i] * (m[i] - p[i]);
                    }
                });
            });
        }
    }

    /// Change the speeds inside of the box by the pressure, less a `jump` at
    /// each face. The sides that touch the parent come separately.
    pub(super) fn push_loaded(&mut self, jump: &[Vec<f64>; 3], scale: f64) {
        let s = self.patch.shape;
        for d in 0..3 {
            let (give, jump, p, t) = (&self.give[d], &jump[d], &self.p, s.stride[d]);
            let ends = self.patch.ends[d].map(|e| e == End::Parent);
            for_each_row_of(&mut self.u[d], s.plane(), |k, plane| {
                face_rows(s, d, k, |local, q, n| {
                    for i in 0..n {
                        let c = [i, local / s.m[0] - PAD, k - PAD][d];
                        if (c == 0 && ends[0]) || (c == s.n[d] && ends[1]) {
                            continue;
                        }
                        let q = q + i;
                        plane[local + i] += scale * give[q] * (p[q - t] - p[q] - jump[q]);
                    }
                });
            });
        }
    }

    /// The same where the box touches its parent.
    pub(super) fn push_joints(&mut self, phi: &[f64], outer: &[f64]) {
        let r = 1. / (1.5 * self.patch.h);
        for j in &self.joints {
            for (q, own) in j.faces.into_iter().zip(j.seen(|q| phi[q])) {
                let change = r * j.inward * (outer[j.outer] - own);
                self.u[j.axis][q] += change * self.give[j.axis][q];
            }
        }
    }

    /// One stage: `a` of the speeds at the start and `b` of the moved ones.
    pub(super) fn advance(&mut self, parent: Option<&Fields>, dt: f64, [a, b]: [f64; 2]) {
        let s = self.patch.shape;
        let scale = dt / self.patch.h;
        let mut next = std::mem::take(&mut self.next);
        for (d, next) in next.iter_mut().enumerate() {
            let f = &*self;
            for_each_row_of(next, s.plane(), |k, plane| {
                let mut gain = [0.; MAX_VOXEL_AXIS_CELLS + 1];
                face_rows(s, d, k, |local, q, n| {
                    let gain = &mut gain[..n];
                    gain.fill(0.);
                    f.move_along(d, q, gain);
                    f.move_across(d, (d + 1) % 3, q, gain);
                    f.move_across(d, (d + 2) % 3, q, gain);
                    if f.turn != 0. && d > 0 {
                        f.turn_row(d, q, gain);
                    }
                    let (u, old) = (&f.u[d][q..][..n], &f.old[d][q..][..n]);
                    let (light, give) = (&f.light[d][q..][..n], &f.give[d][q..][..n]);
                    let (low, high) = (&f.p[q - s.stride[d]..][..n], &f.p[q..][..n]);
                    for (i, out) in plane[local..local + n].iter_mut().enumerate() {
                        let push = give[i] * (low[i] - high[i]);
                        let moved = u[i] + scale * (light[i] * gain[i] + push);
                        // Given speeds stay.
                        *out = if give[i] > 0. {
                            a * old[i] + b * moved
                        } else {
                            u[i]
                        };
                    }
                });
            });
        }
        self.next = next;
        if let Some(parent) = parent {
            self.join_pressure(parent, b * dt);
        }
        // The values around the box follow with the next exchange.
        std::mem::swap(&mut self.u, &mut self.next);
    }

    /// Change of the directions of Y and Z in the turning grid, from the other
    /// of both speeds in the open faces around.
    fn turn_row(&self, d: usize, q: usize, gain: &mut [f64]) {
        let s = self.patch.shape;
        let e = 3 - d;
        let (u, open) = (&self.u[e], &self.open[e]);
        let (back, ahead) = (s.stride[d], s.stride[e]);
        let rate = if d == 1 { self.turn } else { -self.turn } * self.patch.h;
        for (i, gain) in gain.iter_mut().enumerate() {
            let q = q + i;
            let (mut sum, mut all) = (0., 0.);
            for q in [q - back, q, q - back + ahead, q + ahead] {
                sum += u[q] * open[q];
                all += open[q];
            }
            // The mass of the face cancels here.
            let light = self.light[d][q];
            if all > 0. && light > 0. {
                *gain += rate * sum / (all * light);
            }
        }
    }

    /// Momentum that enters the fluid of each face of a row from both faces
    /// next to it along the axis `d` of the speed.
    #[inline(always)]
    fn move_along(&self, d: usize, q: usize, gain: &mut [f64]) {
        let (n, t) = (gain.len(), self.patch.shape.stride[d]);
        let (u, flow, open) = (&self.u[d], &self.flow[d], &self.open[d]);
        let at = [q - 2 * t, q - t, q, q + t, q + 2 * t];
        let [u0, u1, u2, u3, u4] = at.map(|q| &u[q..][..n]);
        let [f1, f2, f3] = [at[1], at[2], at[3]].map(|q| &flow[q..][..n]);
        let [o1, o2, o3] = [at[1], at[2], at[3]].map(|q| &open[q..][..n]);
        let [n1, n2] = [at[1], at[2]].map(|q| &self.nu[q..][..n]);
        let r = 2. / self.patch.h;
        for (i, gain) in gain.iter_mut().enumerate() {
            let low = 0.5 * (f1[i] + f2[i]);
            let high = 0.5 * (f2[i] + f3[i]);
            let from_low = low * (third(low, u0[i], u1[i], u2[i], u3[i]) - u2[i]);
            let to_high = high * (third(high, u1[i], u2[i], u3[i], u4[i]) - u2[i]);
            let stress_low = both(o1[i], o2[i]) * n1[i] * (u2[i] - u1[i]);
            let stress_high = both(o2[i], o3[i]) * n2[i] * (u3[i] - u2[i]);
            *gain += from_low - to_high + r * (stress_high - stress_low);
        }
    }

    /// The same for the faces next to it along another axis `e`.
    #[inline(always)]
    fn move_across(&self, d: usize, e: usize, q: usize, gain: &mut [f64]) {
        let (n, s) = (gain.len(), self.patch.shape);
        let (t, back) = (s.stride[e], s.stride[d]);
        let (u, w, flow) = (&self.u[d], &self.u[e], &self.flow[e]);
        let (open, side, nu) = (&self.open[d], &self.open[e], &self.nu);
        let at = [q - 2 * t, q - t, q, q + t, q + 2 * t];
        let [u0, u1, u2, u3, u4] = at.map(|q| &u[q..][..n]);
        let [o1, o2, o3] = [at[1], at[2], at[3]].map(|q| &open[q..][..n]);
        // Cells behind and ahead of the face, on its low and high side.
        let corners = [q - back, q, q - back + t, q + t];
        let [f0, f1, f2, f3] = corners.map(|q| &flow[q..][..n]);
        let [w0, w1, w2, w3] = corners.map(|q| &w[q..][..n]);
        let [s0, s1, s2, s3] = corners.map(|q| &side[q..][..n]);
        let [n0, n1] = [q - back - t, q - t].map(|q| &nu[q..][..n]);
        let [n2, n3, n4, n5] = corners.map(|q| &nu[q..][..n]);
        let r = 1. / self.patch.h;
        for (i, gain) in gain.iter_mut().enumerate() {
            let low = 0.5 * (f0[i] + f1[i]);
            let high = 0.5 * (f2[i] + f3[i]);
            let from_low = low * (third(low, u0[i], u1[i], u2[i], u3[i]) - u2[i]);
            let to_high = high * (third(high, u1[i], u2[i], u3[i], u4[i]) - u2[i]);
            // Stress acts only between faces that are both open.
            let middle = n2[i] + n3[i];
            let nu_low = 0.25 * (n0[i] + n1[i] + middle);
            let nu_high = 0.25 * (n4[i] + n5[i] + middle);
            let open_low = both(o1[i], o2[i]) * both(s0[i], s1[i]);
            let open_high = both(o2[i], o3[i]) * both(s2[i], s3[i]);
            let stress_low = open_low * nu_low * (u2[i] - u1[i] + w1[i] - w0[i]);
            let stress_high = open_high * nu_high * (u3[i] - u2[i] + w3[i] - w2[i]);
            *gain += from_low - to_high + r * (stress_high - stress_low);
        }
    }

    /// Replace the pressure differences at the sides that touch the parent.
    fn join_pressure(&mut self, parent: &Fields, dt: f64) {
        let (s, h) = (self.patch.shape, self.patch.h);
        for j in &self.joints {
            let t = s.stride[j.axis];
            for (q, own) in j.faces.into_iter().zip(j.seen(|q| self.p[q])) {
                let right = j.inward * (parent.p[j.outer] - own) / 1.5;
                let wrong = self.p[q - t] - self.p[q];
                self.next[j.axis][q] += dt / h * self.give[j.axis][q] * (right - wrong);
            }
        }
    }

    /// Molecular and eddy viscosity of each cell.
    pub(super) fn viscosity(&mut self, nu: f64, constant: f64) {
        let s = self.patch.shape;
        if constant == 0. {
            self.nu.fill(nu);
            return;
        }
        let u = &self.u;
        let [x, y, z] = s.stride;
        for_each_row_of(&mut self.nu, s.plane(), |k, plane| {
            plane.fill(nu);
            if k < PAD || k >= PAD + s.n[2] {
                return;
            }
            for j in 0..s.n[1] {
                let local = PAD + s.m[0] * (j + PAD);
                let q0 = local + k * s.stride[2];
                for (i, out) in plane[local..local + s.n[0]].iter_mut().enumerate() {
                    let q = q0 + i;
                    // Differences between cell centers, times the spacing.
                    let g: [[f64; 3]; 3] = std::array::from_fn(|d| {
                        let (v, t) = (&u[d], [x, y, z][d]);
                        std::array::from_fn(|e| {
                            if e == d {
                                return v[q + t] - v[q];
                            }
                            let o = [x, y, z][e];
                            0.25 * (v[q + o] + v[q + o + t] - v[q - o] - v[q - o + t])
                        })
                    });
                    *out += constant * constant * self.patch.h * wale(&g);
                }
            }
        });
    }
}

#[inline(always)]
fn both(a: f64, b: f64) -> f64 {
    if a * b > 0. { 0.5 * (a + b) } else { 0. }
}

/// Speed between `l1` and `r1`, from two values upstream and one downstream.
#[inline(always)]
fn third(flow: f64, l2: f64, l1: f64, r1: f64, r2: f64) -> f64 {
    let up = (2. * r1 + 5. * l1 - l2) / 6.;
    let down = (2. * l1 + 5. * r1 - r2) / 6.;
    if flow > 0. { up } else { down }
}

fn wale(g: &[[f64; 3]; 3]) -> f64 {
    let sq: [[f64; 3]; 3] =
        std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| g[i][k] * g[k][j]).sum()));
    let trace = (sq[0][0] + sq[1][1] + sq[2][2]) / 3.;
    let (mut ss, mut dd) = (0., 0.);
    for i in 0..3 {
        for j in 0..3 {
            let a = 0.5 * (g[i][j] + g[j][i]);
            let b = 0.5 * (sq[i][j] + sq[j][i]) - if i == j { trace } else { 0. };
            ss += a * a;
            dd += b * b;
        }
    }
    let below = ss * ss * ss.sqrt() + dd.sqrt() * dd.sqrt().sqrt() * dd.sqrt();
    if below > 0. {
        dd * dd.sqrt() / below
    } else {
        0.
    }
}
