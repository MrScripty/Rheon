//! Pressure of all boxes at once. Conjugate gradients on the cells that no
//! finer box covers, with one multigrid cycle through all boxes per iteration.
use super::FlowError;
use super::{
    fields::{Fields, Joint},
    floating::Coupled,
    grid::{End, PAD, Patch, Shape},
    momentum::seen,
};
use crate::parallel::for_each_row_of;
use std::ops::{Add, Mul, Sub};

/// Limit of the iterations.
const MOST: usize = 200;
/// Steps of the smoother for errors shorter than four cells.
const STEPS: [f32; 2] = [0.5695, 1.733];

/// Single precision is enough for a correction that the iterations improve.
pub(super) trait Real:
    Copy + Send + Sync + Default + Add<Output = Self> + Sub<Output = Self> + Mul<Output = Self>
{
}
impl Real for f32 {}
impl Real for f64 {}

struct Stage {
    shape: Shape,
    /// Conductance of the low side of each cell, also towards the parent.
    c: [Vec<f32>; 3],
    inverse: Vec<f32>,
    x: Vec<f32>,
    b: Vec<f32>,
    t: Vec<f32>,
    /// First parent cell, if the next stage is larger than this one.
    low: [usize; 3],
}

/// One cell of the parent next to four of a box, as in [Joint].
#[derive(Clone)]
struct Link {
    outer: usize,
    cells: [usize; 4],
    share: [f64; 4],
    apart: f64,
    conductance: f64,
}

impl Link {
    fn new(j: &Joint, h: f64) -> Self {
        Self {
            outer: j.outer,
            cells: j.cells,
            share: j.share,
            apart: j.apart,
            conductance: j.ease * h / 1.5,
        }
    }
}

pub(super) struct Poisson {
    shapes: Vec<Shape>,
    /// Conductance between cells of one box that are both in use.
    c: Vec<[Vec<f64>; 3]>,
    /// Links of each box to its parent.
    joints: Vec<Vec<Link>>,
    parents: Vec<usize>,
    /// Inverse of the squared area of a side.
    weights: Vec<f64>,
    stages: Vec<Stage>,
    r: Vec<Vec<f64>>,
    z: Vec<Vec<f64>>,
    d: Vec<Vec<f64>>,
    q: Vec<Vec<f64>>,
    covered: Vec<Vec<[[usize; 3]; 2]>>,
}

/// Rows of cells of a plane, as ranges of the plane.
fn rows(s: Shape, plane: usize) -> Option<impl Iterator<Item = (usize, usize)>> {
    let inside = plane >= PAD && plane < PAD + s.n[2];
    inside.then(move || {
        (0..s.n[1]).map(move |j| {
            let local = PAD + s.m[0] * (j + PAD);
            (local, local + plane * s.stride[2])
        })
    })
}

/// Change each row of cells of `out`.
fn each_row<T: Send>(s: Shape, out: &mut [T], f: impl Fn(usize, &mut [T]) + Sync) {
    for_each_row_of(out, s.plane(), |k, plane| {
        if let Some(rows) = rows(s, k) {
            for (local, start) in rows {
                f(start, &mut plane[local..local + s.n[0]]);
            }
        }
    });
}

/// Sum over the cells, independent of the number of threads.
fn sum(s: Shape, f: impl Fn(usize) -> f64 + Sync) -> f64 {
    let planes = crate::parallel::map_costly(s.n[2], |k| {
        rows(s, k + PAD).map_or(0., |rows| {
            rows.map(|(_, start)| {
                let mut lanes = [0.; 8];
                let whole = s.n[0] / 8 * 8;
                for i in (0..whole).step_by(8) {
                    for (l, lane) in lanes.iter_mut().enumerate() {
                        *lane += f(start + i + l);
                    }
                }
                let rest: f64 = (whole..s.n[0]).map(|i| f(start + i)).sum();
                rest + lanes.iter().sum::<f64>()
            })
            .sum::<f64>()
        })
    });
    planes.iter().sum()
}

/// Inflow of each cell of a row at the pressures `x`.
#[inline(always)]
fn flow_row<T: Real>(
    s: Shape,
    c: &[Vec<T>; 3],
    x: &[T],
    start: usize,
    mut put: impl FnMut(usize, T),
) {
    let n = s.n[0];
    let [sy, sz] = [s.stride[1], s.stride[2]];
    let x0 = &x[start - 1..start + n + 1];
    let [ys, yn] = [&x[start - sy..][..n], &x[start + sy..][..n]];
    let [zs, zn] = [&x[start - sz..][..n], &x[start + sz..][..n]];
    let cx = &c[0][start..start + n + 1];
    let [cs, cn] = [&c[1][start..][..n], &c[1][start + sy..][..n]];
    let [cb, ct] = [&c[2][start..][..n], &c[2][start + sz..][..n]];
    for i in 0..n {
        let m = x0[i + 1];
        let flow = cx[i] * (x0[i] - m)
            + cx[i + 1] * (x0[i + 2] - m)
            + cs[i] * (ys[i] - m)
            + cn[i] * (yn[i] - m)
            + cb[i] * (zs[i] - m)
            + ct[i] * (zn[i] - m);
        put(i, flow);
    }
}

impl Stage {
    fn new(shape: Shape, low: [usize; 3]) -> Self {
        let zero = || vec![0.; shape.len()];
        Self {
            shape,
            c: std::array::from_fn(|_| zero()),
            inverse: zero(),
            x: zero(),
            b: zero(),
            t: zero(),
            low,
        }
    }

    fn invert(&mut self) {
        let s = self.shape;
        let c = &self.c;
        each_row(s, &mut self.inverse, |start, out| {
            for (i, v) in out.iter_mut().enumerate() {
                let q = start + i;
                let sum: f32 = (0..3).map(|d| c[d][q] + c[d][q + s.stride[d]]).sum();
                *v = if sum > 0. { 1. / sum } else { 0. };
            }
        });
    }

    fn smooth(&mut self, step: f32) {
        let (s, c, x, b, inv) = (self.shape, &self.c, &self.x, &self.b, &self.inverse);
        each_row(s, &mut self.t, |start, out| {
            let n = s.n[0];
            let (x0, b, inv) = (&x[start..][..n], &b[start..][..n], &inv[start..][..n]);
            flow_row(s, c, x, start, |i, flow| {
                out[i] = x0[i] + step * inv[i] * (b[i] + flow);
            });
        });
        std::mem::swap(&mut self.x, &mut self.t);
    }

    fn start(&mut self) {
        let (s, b, inv) = (self.shape, &self.b, &self.inverse);
        // Both arrays hold zeros around the box, also after a swap.
        for v in [&mut self.x, &mut self.t] {
            clear_outside(s, v);
        }
        each_row(s, &mut self.x, |start, out| {
            for (i, v) in out.iter_mut().enumerate() {
                *v = STEPS[0] * inv[start + i] * b[start + i];
            }
        });
    }

    /// Smooth from zero and hand the rest to the next stage.
    fn descend(&mut self, coarse: &mut Stage, nested: bool) {
        self.start();
        self.smooth(STEPS[1]);
        self.residual();
        restrict(self, coarse, nested);
    }

    /// Add the correction of the next stage and smooth in reverse order.
    fn ascend(&mut self, coarse: &Stage, nested: bool) {
        prolong(self, coarse, nested);
        self.smooth(STEPS[1]);
        self.smooth(STEPS[0]);
    }

    /// Solve the smallest grid.
    fn finish(&mut self) {
        self.start();
        for _ in 0..8 {
            self.smooth(STEPS[1]);
            self.smooth(STEPS[0]);
        }
        self.smooth(STEPS[1]);
    }

    fn residual(&mut self) {
        let (s, c, x, b) = (self.shape, &self.c, &self.x, &self.b);
        each_row(s, &mut self.t, |start, out| {
            let b = &b[start..][..s.n[0]];
            flow_row(s, c, x, start, |i, flow| out[i] = b[i] + flow);
        });
    }
}

impl Poisson {
    /// Boxes come after their parents.
    pub fn new(levels: &[Fields]) -> Self {
        let patches: Vec<&Patch> = levels.iter().map(|f| &f.patch).collect();
        let mut covered = vec![Vec::new(); levels.len()];
        for p in &patches[1..] {
            covered[p.parent].push([p.low, p.high]);
        }
        // One stage for each box, then ever coarser grids for the tank.
        let mut stages: Vec<Stage> = patches.iter().map(|p| Stage::new(p.shape, p.low)).collect();
        let mut n = patches[0].shape.n;
        while n.iter().product::<usize>() > 8 {
            n = n.map(|n| n.div_ceil(2));
            stages.push(Stage::new(Shape::new(n), [0; 3]));
        }
        let shapes: Vec<_> = patches.iter().map(|p| p.shape).collect();
        let zero = || shapes.iter().map(|s| vec![0.; s.len()]).collect::<Vec<_>>();
        let sides = || {
            shapes
                .iter()
                .map(|s| std::array::from_fn(|_| vec![0.; s.len()]))
        };
        let mut poisson = Self {
            c: sides().collect(),
            joints: vec![Vec::new(); levels.len()],
            parents: patches.iter().map(|p| p.parent).collect(),
            weights: patches.iter().map(|p| p.h.powi(-4)).collect(),
            stages,
            r: zero(),
            z: zero(),
            d: zero(),
            q: zero(),
            covered,
            shapes,
        };
        poisson.refresh(levels);
        poisson
    }

    /// Take over the present conductances of the faces.
    pub fn refresh(&mut self, levels: &[Fields]) {
        for (l, f) in levels.iter().enumerate() {
            let (s, h) = (f.patch.shape, f.patch.h);
            for d in 0..3 {
                let (open, give) = (&f.open[d], &f.give[d]);
                for_each_row_of(&mut self.c[l][d], s.plane(), |k, plane| {
                    let from = k * s.plane();
                    let sides = open[from..].iter().zip(&give[from..]);
                    for (c, (open, give)) in plane.iter_mut().zip(sides) {
                        *c = open * give * h;
                    }
                });
                let c = &self.c[l][d];
                for_each_row_of(&mut self.stages[l].c[d], s.plane(), |k, plane| {
                    for (to, c) in plane.iter_mut().zip(&c[k * s.plane()..]) {
                        *to = *c as f32;
                    }
                });
            }
            let joints = f.joints.iter().map(|j| Link::new(j, h));
            self.joints[l].clear();
            self.joints[l].extend(joints);
        }
        for l in (1..levels.len()).rev() {
            let p = &levels[l].patch;
            let (a, b) = self.stages.split_at_mut(l);
            merge(&mut a[p.parent], &b[0], p);
            // Three quarters of a parent cell lie between the centers.
            for (d, c) in b[0].c.iter_mut().enumerate() {
                for side in [0, 1] {
                    if p.ends[d][side] == End::Parent {
                        levels[l].face_plane(d, side, |q| c[q] *= 2. / 3.);
                    }
                }
            }
        }
        let chain: Vec<usize> = std::iter::once(0)
            .chain(levels.len()..self.stages.len())
            .collect();
        for pair in chain.windows(2) {
            let (a, b) = self.stages.split_at_mut(pair[1]);
            let (fine, coarse) = (&a[pair[0]], &mut b[0]);
            let whole = Patch {
                shape: fine.shape,
                h: 0.,
                origin: [0.; 3],
                ends: [[End::Slip; 2]; 3],
                parent: 0,
                low: [0; 3],
                high: coarse.shape.n,
            };
            merge(coarse, fine, &whole);
        }
        for stage in &mut self.stages {
            stage.invert();
        }
        for (l, f) in levels.iter().enumerate() {
            let s = f.patch.shape;
            for (d, c) in self.c[l].iter_mut().enumerate() {
                for side in [0, 1] {
                    if f.patch.ends[d][side] == End::Parent {
                        f.face_plane(d, side, |q| c[q] = 0.);
                    }
                }
            }
            // Cells under a finer box take no part.
            for &[low, high] in &self.covered[l] {
                for k in low[2]..high[2] {
                    for j in low[1]..high[1] {
                        for q in s.cell([low[0], j, k])..s.cell([high[0], j, k]) {
                            for (c, t) in self.c[l].iter_mut().zip(s.stride) {
                                c[q] = 0.;
                                c[q + t] = 0.;
                            }
                        }
                    }
                }
            }
        }
    }

    #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
    pub fn conductances(&self) -> &[[Vec<f64>; 3]] {
        &self.c
    }

    /// The boxes and then the coarser tanks of a cycle.
    #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
    pub fn grids(&self) -> impl Iterator<Item = rheon_cuda::FlowStage<'_>> {
        self.stages.iter().map(|k| rheon_cuda::FlowStage {
            cells: k.shape.n,
            low: k.low,
            conductance: k.c.each_ref().map(Vec::as_slice),
            inverse: &k.inverse,
        })
    }

    fn apply(&mut self) {
        for (l, &s) in self.shapes.iter().enumerate() {
            let (c, d) = (&self.c[l], &self.d[l]);
            each_row(s, &mut self.q[l], |start, out| {
                flow_row(s, c, d, start, |i, flow| out[i] = -flow);
            });
        }
        for (l, joints) in self.joints.iter().enumerate() {
            let parent = self.parents[l];
            for j in joints {
                let outside = self.d[parent][j.outer];
                let inside = seen(&j.share, j.apart, j.cells.map(|q| self.d[l][q]));
                for (k, own) in inside.into_iter().enumerate() {
                    let flow = j.conductance * j.share[k] * (outside - own);
                    self.q[parent][j.outer] += flow;
                    self.q[l][j.cells[k]] -= flow;
                }
            }
        }
    }

    /// One cycle from the residual to a correction of all boxes.
    fn cycle(&mut self) {
        let boxes = self.shapes.len();
        for ((stage, r), &s) in self.stages.iter_mut().zip(&self.r).zip(&self.shapes) {
            each_row(s, &mut stage.b, |start, out| {
                for (b, r) in out.iter_mut().zip(&r[start..]) {
                    *b = *r as f32;
                }
            });
        }
        // Down through the boxes, each before its parent, then the tank.
        let count = self.stages.len();
        for k in (1..boxes).rev() {
            let (a, b) = self.stages.split_at_mut(k);
            b[0].descend(&mut a[self.parents[k]], true);
        }
        let chain: Vec<usize> = std::iter::once(0).chain(boxes..count).collect();
        for pair in chain.windows(2) {
            let (a, b) = self.stages.split_at_mut(pair[1]);
            a[pair[0]].descend(&mut b[0], false);
        }
        self.stages[chain[chain.len() - 1]].finish();
        for pair in chain.windows(2).rev() {
            let (a, b) = self.stages.split_at_mut(pair[1]);
            a[pair[0]].ascend(&b[0], false);
        }
        for k in 1..boxes {
            let (a, b) = self.stages.split_at_mut(k);
            b[0].ascend(&a[self.parents[k]], true);
        }
        for (l, &s) in self.shapes.iter().enumerate() {
            let x = &self.stages[l].x;
            each_row(s, &mut self.z[l], |start, out| {
                for (z, x) in out.iter_mut().zip(&x[start..]) {
                    *z = f64::from(*x);
                }
            });
            for &[low, high] in &self.covered[l] {
                clear(s, &mut self.z[l], low, high);
            }
        }
    }

    fn dot(&self, a: &[Vec<f64>], b: &[Vec<f64>]) -> f64 {
        let parts = self.shapes.iter().zip(a.iter().zip(b));
        parts.map(|(&s, (a, b))| sum(s, |i| a[i] * b[i])).sum()
    }

    /// Mean square of the rest, in parts of the area of a side.
    fn rest(&self) -> f64 {
        let parts = self.shapes.iter().zip(&self.r).zip(&self.weights);
        let sum: f64 = parts.map(|((&s, r), w)| w * sum(s, |i| r[i] * r[i])).sum();
        sum / self.shapes.iter().map(Shape::cells).sum::<usize>() as f64
    }

    /// Largest net flow of a cell after the last solution, per volume.
    pub fn largest_rest(&self) -> f64 {
        let parts = self.shapes.iter().zip(&self.r).zip(&self.weights);
        let each = parts.map(|((&s, r), w)| {
            let planes = crate::parallel::map_costly(s.n[2], |k| {
                let cells = rows(s, k + PAD).into_iter().flatten();
                cells.fold(0f64, |most, (_, start)| {
                    r[start..][..s.n[0]]
                        .iter()
                        .fold(most, |m, v| m.max(v.abs()))
                })
            });
            planes.into_iter().fold(0., f64::max) * w.powf(0.75)
        });
        each.fold(0., f64::max)
    }

    /// Solve for the pressure whose flow cancels `b`, until the root mean
    /// square of the rest per area falls below `target`. Returns the number
    /// of iterations.
    pub fn solve(
        &mut self,
        b: &[Vec<f64>],
        x: &mut [Vec<f64>],
        target: f64,
        coupled: &[Coupled],
    ) -> Result<usize, FlowError> {
        for l in 0..self.shapes.len() {
            x[l].fill(0.);
            self.r[l].copy_from_slice(&b[l]);
            for &[low, high] in &self.covered[l] {
                clear(self.shapes[l], &mut self.r[l], low, high);
            }
        }
        let mut norm = self.rest().sqrt();
        let mut rz = 0.;
        for it in 0..MOST {
            if norm <= target {
                return Ok(it);
            }
            self.cycle();
            let new = self.dot(&self.r, &self.z);
            let beta = if it == 0 { 0. } else { new / rz };
            rz = new;
            for (l, &s) in self.shapes.iter().enumerate() {
                let z = &self.z[l];
                each_row(s, &mut self.d[l], |start, out| {
                    for (v, z) in out.iter_mut().zip(&z[start..]) {
                        *v = z + beta * *v;
                    }
                });
            }
            self.apply();
            for body in coupled {
                body.apply(&self.d, &mut self.q);
            }
            let alpha = rz / self.dot(&self.d, &self.q);
            for (l, &s) in self.shapes.iter().enumerate() {
                let (d, q) = (&self.d[l], &self.q[l]);
                each_row(s, &mut x[l], |start, out| {
                    for (v, d) in out.iter_mut().zip(&d[start..]) {
                        *v += alpha * d;
                    }
                });
                each_row(s, &mut self.r[l], |start, out| {
                    for (v, q) in out.iter_mut().zip(&q[start..]) {
                        *v -= alpha * q;
                    }
                });
            }
            norm = self.rest().sqrt();
        }
        Err(FlowError::Pressure(norm / target))
    }
}

fn clear(s: Shape, v: &mut [f64], low: [usize; 3], high: [usize; 3]) {
    for k in low[2]..high[2] {
        for j in low[1]..high[1] {
            let q = s.cell([low[0], j, k]);
            v[q..q + high[0] - low[0]].fill(0.);
        }
    }
}

fn clear_outside(s: Shape, v: &mut [f32]) {
    let n = s.n;
    for_each_row_of(v, s.plane(), |k, plane| {
        if k < PAD || k >= PAD + n[2] {
            plane.fill(0.);
            return;
        }
        for (j, row) in plane.chunks_mut(s.m[0]).enumerate() {
            if j < PAD || j >= PAD + n[1] {
                row.fill(0.);
            } else {
                row[..PAD].fill(0.);
                row[PAD + n[0]..].fill(0.);
            }
        }
    });
}

/// Conductances of the parent cells under a box, from those of the box.
fn merge(coarse: &mut Stage, fine: &Stage, p: &Patch) {
    let (s, f) = (coarse.shape, fine.shape);
    for d in 0..3 {
        let (a, b) = ((d + 1) % 3, (d + 2) % 3);
        let size: [usize; 3] = std::array::from_fn(|e| p.high[e] - p.low[e]);
        let fine = &fine.c[d];
        for_each_row_of(&mut coarse.c[d], s.plane(), |plane, out| {
            let from = PAD + p.low[2];
            if !(from..from + size[2] + usize::from(d == 2)).contains(&plane) {
                return;
            }
            let k = plane - from;
            for j in 0..size[1] + usize::from(d == 1) {
                for i in 0..size[0] + usize::from(d == 0) {
                    let c = [i, j, k];
                    // Joints with a larger box are set by the larger box.
                    let end = c[d] == 0 || c[d] == size[d];
                    let side = usize::from(c[d] != 0);
                    if end && p.ends[d][side] == End::Parent {
                        continue;
                    }
                    let mut sum = 0.;
                    for t in 0..4 {
                        let mut q = c.map(|c| 2 * c);
                        q[a] += t % 2;
                        q[b] += t / 2;
                        if q[a] < f.n[a] && q[b] < f.n[b] {
                            q[d] = q[d].min(f.n[d]);
                            sum += fine[f.cell(q)];
                        }
                    }
                    let q = s.cell(std::array::from_fn(|e| c[e] + p.low[e]));
                    out[q - plane * s.plane()] = 0.5 * sum;
                }
            }
        });
    }
}

/// Parent cells of a stage inside of the next one.
fn size(fine: &Stage) -> [usize; 3] {
    fine.shape.n.map(|n| n.div_ceil(2))
}

fn restrict(fine: &Stage, coarse: &mut Stage, nested: bool) {
    let (f, s, t) = (fine.shape, coarse.shape, &fine.t);
    let (low, size) = (fine.low, size(fine));
    for_each_row_of(&mut coarse.b, s.plane(), |k, plane| {
        let Some(k) = k.checked_sub(PAD + low[2]).filter(|&k| k < size[2]) else {
            return;
        };
        for j in 0..size[1] {
            let start = s.m[0] * (j + low[1] + PAD) + low[0] + PAD;
            let row = &mut plane[start..start + size[0]];
            row.fill(0.);
            for (c, b) in [
                (2 * k, 2 * j),
                (2 * k, 2 * j + 1),
                (2 * k + 1, 2 * j),
                (2 * k + 1, 2 * j + 1),
            ] {
                if c >= f.n[2] || b >= f.n[1] {
                    continue;
                }
                let t = &t[f.cell([0, b, c])..][..f.n[0]];
                for (v, t) in row.iter_mut().zip(t.chunks(2)) {
                    *v += t.iter().sum::<f32>();
                }
            }
        }
    });
    if nested {
        // What the smoothing took from the cells around the box.
        joints_of(fine, s, |d, high, inside, outside| {
            let face = if high { inside + f.stride[d] } else { inside };
            coarse.b[outside] += fine.c[d][face] * fine.x[inside];
        });
    }
}

/// Cells at the sides of a box with the parent cell outside. Only sides with
/// a conductance count.
fn joints_of(fine: &Stage, parent: Shape, mut f: impl FnMut(usize, bool, usize, usize)) {
    let s = fine.shape;
    for d in 0..3 {
        let (a, b) = ((d + 1) % 3, (d + 2) % 3);
        for high in [false, true] {
            let edge = if high {
                fine.low[d] + size(fine)[d] >= parent.n[d]
            } else {
                fine.low[d] == 0
            };
            if edge {
                continue;
            }
            for v in 0..s.n[b] {
                for u in 0..s.n[a] {
                    let mut q = [0; 3];
                    q[a] = u;
                    q[b] = v;
                    q[d] = if high { s.n[d] - 1 } else { 0 };
                    let mut c: [usize; 3] = std::array::from_fn(|e| fine.low[e] + q[e] / 2);
                    c[d] = if high { c[d] + 1 } else { c[d] - 1 };
                    f(d, high, s.cell(q), parent.cell(c));
                }
            }
        }
    }
}

fn prolong(fine: &mut Stage, coarse: &Stage, nested: bool) {
    let (f, s, x, low) = (fine.shape, coarse.shape, &coarse.x, fine.low);
    for_each_row_of(&mut fine.x, f.plane(), |k, plane| {
        if let Some(rows) = rows(f, k) {
            for (j, (local, _)) in rows.enumerate() {
                let from = s.cell([low[0], low[1] + j / 2, low[2] + (k - PAD) / 2]);
                for (v, x) in plane[local..local + f.n[0]].chunks_mut(2).zip(&x[from..]) {
                    for v in v {
                        *v += x;
                    }
                }
            }
        }
    });
    if nested {
        let mut set = Vec::new();
        joints_of(fine, s, |d, high, inside, outside| {
            let q = if high {
                inside + f.stride[d]
            } else {
                inside - f.stride[d]
            };
            set.push((q, x[outside]));
        });
        for (q, v) in set {
            fine.x[q] = v;
            fine.t[q] = v;
        }
    }
}
