//! Water and air in one box. Each cube holds a fraction of water below a
//! plane. The water that crosses a side also carries its momentum.
use super::{
    FlowSurface,
    fields::{Fields, Joint},
    grid::{End, PAD, Shape},
    moving::{Region, each_row},
    plane::{PURE, Plane, normal},
};
use crate::parallel::{for_each_row_of, map_costly};
use std::collections::BTreeMap;

/// Fractions of water and what follows from them. Densities are in parts of
/// that of water.
pub(super) struct Surface {
    /// Fraction of water in each cell, also around the box.
    pub f: Vec<f64>,
    /// The same before the last sweep.
    pub last: Vec<f64>,
    /// One where water fills more than half of a cell at the start of a step.
    full: Vec<f64>,
    /// Room for fluid in each cell. It is the open volume, since a larger one would
    /// lose water where bodies move. Only slivers get more, which bounds the
    /// change in a step.
    pub room: Vec<f64>,
    pub planes: Vec<Plane>,
    /// Water through each face, as [Fields::flow].
    pub wet: [Vec<f64>; 3],
    /// Pressure difference across each face from the weight of the water.
    pub jump: [Vec<f64>; 3],
    /// [Fields::give] for the density of water.
    pub give: [Vec<f64>; 3],
    /// Momentum through the low side of the fluid of each face.
    carried: Vec<f64>,
    /// Cells around the box that lie in cells of the parent.
    pub around: Vec<Around>,
    /// Closed cells near open ones, which continue the surface, layer by layer.
    pub hidden: [Vec<Hidden>; 3],
    /// Cells beyond the walls of the tank, which take the value of a cell or a
    /// fixed one.
    pub edges: Vec<(usize, Edge)>,
}

/// An eighth of a cell of the parent, with a bit for the high half of each axis.
pub(super) struct Around {
    pub to: usize,
    pub from: usize,
    pub part: usize,
}

#[derive(Clone, Copy)]
pub(super) enum Edge {
    Cell(usize),
    Value(f64),
}

/// Measure of the water and air that can trade places in a cell.
pub(super) fn loose(f: f64) -> f64 {
    (f * (1. - f)).max(0.)
}

/// Density of a cell in parts of that of water.
#[inline(always)]
pub(super) fn density(f: f64, air: f64) -> f64 {
    air + (1. - air) * f.clamp(0., 1.)
}

/// Set the values of a range of cells or faces.
fn each<T: Send>(
    s: Shape,
    out: &mut [T],
    range: [[isize; 2]; 3],
    value: impl Fn([isize; 3], usize) -> T + Sync,
) {
    let pad = PAD as isize;
    for_each_row_of(out, s.plane(), |k, plane| {
        let z = k as isize - pad;
        if !(range[2][0]..range[2][1]).contains(&z) {
            return;
        }
        for y in range[1][0]..range[1][1] {
            for x in range[0][0]..range[0][1] {
                let q = s.at([x, y, z]);
                plane[q - k * s.plane()] = value([x, y, z], q);
            }
        }
    });
}

fn cells(s: Shape, wide: isize) -> [[isize; 2]; 3] {
    s.n.map(|n| [-wide, n as isize + wide])
}

fn faces(s: Shape, d: usize) -> [[isize; 2]; 3] {
    std::array::from_fn(|e| [0, s.n[e] as isize + isize::from(e == d)])
}

/// Height of a cell or of its surface above the level, in m.
fn height(f: &Fields, set: &FlowSurface, z: f64) -> f64 {
    f.patch.origin[2] + z * f.patch.h - set.level_m
}

/// A closed cell and where its fraction of water comes from.
pub(super) struct Hidden {
    pub at: usize,
    pub from: Near,
}

#[derive(Clone, Copy)]
pub(super) enum Near {
    /// Mean of cells at the same height, as bits for the low and the high side
    /// of X and of Y.
    Beside(u32),
    /// Full below water of any depth.
    Above,
    /// Empty above anything but a full cell.
    Below,
}

/// Cells around a box, from the cells of its parent.
fn cells_around(f: &Fields, outer: Shape) -> Vec<Around> {
    let (p, s) = (&f.patch, f.patch.shape);
    let pad = PAD as isize;
    let range = std::array::from_fn::<_, 3, _>(|e| {
        let more = p.ends[e].map(|end| if end == End::Parent { pad } else { 0 });
        -more[0]..s.n[e] as isize + more[1]
    });
    let mut all = Vec::new();
    for k in range[2].clone() {
        for j in range[1].clone() {
            for i in range[0].clone() {
                let c = [i, j, k];
                if (0..3).all(|e| (0..s.n[e] as isize).contains(&c[e])) {
                    continue;
                }
                let from = |e: usize| p.low[e] as isize + c[e].div_euclid(2);
                let half = |e: usize| c[e].rem_euclid(2) as usize;
                all.push(Around {
                    to: s.at(c),
                    from: outer.at(std::array::from_fn(from)),
                    part: half(0) + 2 * half(1) + 4 * half(2),
                });
            }
        }
    }
    all
}

/// Cells beyond the walls of the tank. The axes follow each other, so that
/// later ones may refer to earlier ones.
fn cells_beyond(f: &Fields, set: &FlowSurface) -> Vec<(usize, Edge)> {
    let (p, s) = (&f.patch, f.patch.shape);
    let mut all: BTreeMap<usize, Edge> = BTreeMap::new();
    for e in 0..3 {
        for side in [0, 1] {
            let end = p.ends[e][side];
            if end == End::Parent {
                continue;
            }
            let (a, b) = ((e + 1) % 3, (e + 2) % 3);
            for v in 0..s.m[b] {
                for u in 0..s.m[a] {
                    let row = u * s.stride[a] + v * s.stride[b];
                    for i in 0..PAD {
                        let at = |i: usize| row + i * s.stride[e];
                        let (n, last) = (s.n[e], PAD + s.n[e] - 1);
                        let (to, edge, mirror) = if side == 0 {
                            (PAD - 1 - i, PAD, PAD + i.min(n - 1))
                        } else {
                            (last + 1 + i, last, last - i.min(n - 1))
                        };
                        let from = match end {
                            End::Inlet => {
                                // Still water up to the level.
                                let layer = (at(to) / s.stride[2]) as f64 - PAD as f64;
                                let part = -height(f, set, layer) / p.h;
                                all.insert(at(to), Edge::Value(part.clamp(0., 1.)));
                                continue;
                            }
                            End::Outlet => at(edge),
                            _ => at(mirror),
                        };
                        let from = all.get(&from).copied().unwrap_or(Edge::Cell(from));
                        all.insert(at(to), from);
                    }
                }
            }
        }
    }
    all.into_iter().collect()
}

/// Three layers of closed cells, as the normals use all cells around.
fn hidden_cells(s: Shape, room: &[f64]) -> [Vec<Hidden>; 3] {
    let mut known: Vec<bool> = room.iter().map(|&v| v > 0.).collect();
    std::array::from_fn(|_| {
        let planes = map_costly(s.n[2], |k| {
            let mut hidden = Vec::new();
            for j in 0..s.n[1] {
                let start = s.cell([0, j, k]);
                for q in (start..start + s.n[0]).filter(|&q| !known[q]) {
                    let [x, y, z] = s.stride;
                    let near = [q - x, q + x, q - y, q + y];
                    let bits = near.iter().enumerate();
                    let bits = bits.fold(0, |b, (k, &q)| b | u32::from(known[q]) << k);
                    let from = if bits > 0 {
                        Near::Beside(bits)
                    } else if known[q + z] {
                        Near::Above
                    } else if known[q - z] {
                        Near::Below
                    } else {
                        continue;
                    };
                    hidden.push(Hidden { at: q, from });
                }
            }
            hidden
        });
        let hidden: Vec<Hidden> = planes.into_iter().flatten().collect();
        for cell in &hidden {
            known[cell.at] = true;
        }
        hidden
    })
}

/// Room for fluid in each cell, at least the mean opening of its sides.
fn find_room(f: &Fields, room: &mut [f64]) {
    let s = f.patch.shape;
    each(s, room, cells(s, 0), |_, q| {
        let sides = (0..3).map(|d| f.open[d][q] + f.open[d][q + s.stride[d]]);
        f.volume[q].max(sides.sum::<f64>() / 24.)
    });
}

impl Surface {
    pub fn new(f: &Fields, parent: Option<Shape>, set: &FlowSurface) -> Self {
        let s = f.patch.shape;
        let zero = || vec![0.; s.len()];
        let mut room = vec![1.; s.len()];
        find_room(f, &mut room);
        let hidden = hidden_cells(s, &room);
        let mut surface = Self {
            f: zero(),
            last: zero(),
            full: zero(),
            room,
            planes: vec![Plane::default(); s.len()],
            wet: std::array::from_fn(|_| zero()),
            jump: std::array::from_fn(|_| zero()),
            give: f.give.clone(),
            carried: zero(),
            around: parent.map_or_else(Vec::new, |outer| cells_around(f, outer)),
            hidden,
            edges: cells_beyond(f, set),
        };
        surface.fill(f, |p| p[2] <= set.level_m);
        surface
    }

    /// Take over the openings after bodies have moved. The fractions in closed
    /// cells continue those around them, so that cells may open.
    pub fn reopen(&mut self, f: &Fields) {
        find_room(f, &mut self.room);
        self.hidden = hidden_cells(f.patch.shape, &self.room);
    }

    /// Keep the volume of the water or of the air, whichever fills less of a
    /// cell, after bodies have moved. The other one makes up for the change of
    /// the room, so that full and empty cells stay so. `before` holds the old
    /// rooms.
    pub fn keep(&mut self, f: &Fields, before: &[f64]) {
        let (s, full, room) = (f.patch.shape, &self.full, &self.room);
        for_each_row_of(&mut self.f, s.plane(), |k, plane| {
            for (i, f) in plane.iter_mut().enumerate() {
                let q = k * s.plane() + i;
                if before[q] <= 0. || room[q] <= 0. || before[q] == room[q] {
                    continue;
                }
                // Slivers may hold a little less than nothing for a while.
                let change = (*f - full[q]) * before[q] / room[q];
                *f = full[q] + change.clamp(-1., 1.);
            }
        });
        self.uncover(f, before);
    }

    /// Water that the last sweeps gave to a full cell because a body pushes into
    /// it, in cells.
    pub fn given(&self, f: &Fields, q: usize) -> f64 {
        let sides = f.patch.shape.stride.iter().zip(&f.flow);
        let all: f64 = sides.map(|(t, flow)| flow[q + t] - flow[q]).sum();
        self.full[q] * all / f.patch.h
    }

    /// Take a part of the water out of the partly filled cells of a region.
    pub fn even_out(&mut self, f: &Fields, region: Region, part: f64) {
        each_row(f.patch.shape.m, region, &mut self.f, |_, out| {
            for f in out {
                *f -= part * loose(*f);
            }
        });
    }

    /// Give cells that a body has left the water of the open cells that they
    /// now touch. What they held inside of a thin wall may come from its other
    /// side.
    fn uncover(&mut self, f: &Fields, before: &[f64]) {
        let (s, room) = (f.patch.shape, &self.room);
        let planes = map_costly(s.n[2], |k| {
            let mut found = Vec::new();
            for j in 0..s.n[1] {
                let start = s.cell([0, j, k]);
                for q in start..start + s.n[0] {
                    if before[q] > 0. || room[q] <= 0. {
                        continue;
                    }
                    let side = |d: usize, high: bool| {
                        let t = s.stride[d];
                        let (near, face) = if high { (q + t, q + t) } else { (q - t, q) };
                        let open = if before[near] > 0. {
                            f.open[d][face]
                        } else {
                            0.
                        };
                        (open, self.f[near])
                    };
                    let beside =
                        [(0, false), (0, true), (1, false), (1, true)].map(|(d, h)| side(d, h));
                    let open: f64 = beside.iter().map(|v| v.0).sum();
                    let (above, below) = (side(2, true), side(2, false));
                    let water = if open > 0. {
                        beside.iter().map(|v| v.0 * v.1).sum::<f64>() / open
                    } else if above.0 > 0. {
                        f64::from(above.1 > PURE)
                    } else if below.0 > 0. {
                        f64::from(below.1 >= 1. - PURE)
                    } else {
                        continue;
                    };
                    found.push((q, water));
                }
            }
            found
        });
        for (q, water) in planes.into_iter().flatten() {
            self.f[q] = water;
        }
    }

    /// Put water where a rule says so.
    pub fn fill(&mut self, f: &Fields, wet: impl Fn([f64; 3]) -> bool + Sync) {
        const N: usize = 8;
        let (s, p) = (f.patch.shape, &f.patch);
        each(s, &mut self.f, cells(s, 0), |c, _| {
            let at = |t: [f64; 3]| {
                wet(std::array::from_fn(|d| {
                    p.origin[d] + (c[d] as f64 + t[d]) * p.h
                }))
            };
            let corner = |k: usize| at([k & 1, k >> 1 & 1, k >> 2].map(|v| v as f64));
            let first = corner(0);
            if (1..8).all(|k| corner(k) == first) && at([0.5; 3]) == first {
                return if first { 1. } else { 0. };
            }
            // Wet lengths of upright lines, so that a level is exact.
            let line = |k: usize| {
                let [x, y] = [k % N, k / N].map(|v| (v as f64 + 0.5) / N as f64);
                let (mut low, mut sum) = (at([x, y, 0.]), 0.);
                for i in 0..N {
                    let [mut a, mut b] = [i, i + 1].map(|v| v as f64 / N as f64);
                    let (start, high) = (a, at([x, y, b]));
                    if low == high {
                        sum += if low { b - a } else { 0. };
                        continue;
                    }
                    let end = b;
                    for _ in 0..40 {
                        let middle = 0.5 * (a + b);
                        if at([x, y, middle]) == low {
                            a = middle;
                        } else {
                            b = middle;
                        }
                    }
                    sum += if low { a - start } else { end - a };
                    low = high;
                }
                sum
            };
            (0..N * N).map(line).sum::<f64>() / (N * N) as f64
        });
    }

    /// Mean fractions of the parent's cells under this box.
    pub fn restrict(&self, f: &Fields, parent: &mut Self, outer: Shape) {
        let (p, s) = (&f.patch, f.patch.shape);
        let range = std::array::from_fn(|d| [p.low[d] as isize, p.high[d] as isize]);
        each(outer, &mut parent.f, range, |c, _| {
            let q = s.at(std::array::from_fn(|d| 2 * (c[d] - p.low[d] as isize)));
            let (mut sum, mut room, mut plain) = (0., 0., 0.);
            for k in 0..8 {
                let q = q + k % 2 + (k / 2 % 2) * s.stride[1] + k / 4 * s.stride[2];
                sum += self.room[q] * self.f[q];
                room += self.room[q];
                plain += 0.125 * self.f[q];
            }
            if room > 0. { sum / room } else { plain }
        });
    }

    /// Room of the parent's cells under this box.
    pub fn restrict_room(&self, f: &Fields, parent: &mut Self, outer: Shape) {
        let (p, s) = (&f.patch, f.patch.shape);
        let range = std::array::from_fn(|d| [p.low[d] as isize, p.high[d] as isize]);
        each(outer, &mut parent.room, range, |c, _| {
            let q = s.at(std::array::from_fn(|d| 2 * (c[d] - p.low[d] as isize)));
            let room = (0..8)
                .map(|k| self.room[q + k % 2 + (k / 2 % 2) * s.stride[1] + k / 4 * s.stride[2]]);
            0.125 * room.sum::<f64>()
        });
    }

    /// Fractions around the box and in closed cells, then all planes.
    pub fn complete(&mut self, f: &Fields, parent: Option<&Self>) {
        let s = f.patch.shape;
        if let Some(parent) = parent {
            for cell in &self.around {
                let low = [0, 1, 2].map(|d| 0.5 * (cell.part >> d & 1) as f64);
                self.f[cell.to] = parent.planes[cell.from].share(low, [0.5; 3]);
            }
        }
        let [x, y, z] = s.stride;
        for cell in self.hidden.iter().flatten() {
            let q = cell.at;
            self.f[q] = match cell.from {
                Near::Beside(cells) => {
                    let near = [q - x, q + x, q - y, q + y].into_iter().enumerate();
                    let near = near.filter(|(k, _)| cells >> k & 1 == 1);
                    let sum: f64 = near.map(|(_, q)| self.f[q]).sum();
                    sum / f64::from(cells.count_ones())
                }
                Near::Above => f64::from(self.f[q + z] > PURE),
                Near::Below => f64::from(self.f[q - z] >= 1. - PURE),
            };
        }
        for &(to, from) in &self.edges {
            self.f[to] = match from {
                Edge::Cell(q) => self.f[q],
                Edge::Value(v) => v,
            };
        }
        let fractions = &self.f;
        each(s, &mut self.planes, cells(s, 1), |_, q| {
            let part = fractions[q];
            if part <= PURE || part >= 1. - PURE {
                return Plane::new([0.; 3], part);
            }
            let around = std::array::from_fn(|k| {
                let [x, y, z] = [k % 3, k / 3 % 3, k / 9];
                fractions[q + x + y * s.stride[1] + z * s.stride[2] - 1 - s.stride[1] - s.stride[2]]
            });
            Plane::new(normal(&around), part)
        });
    }

    /// Note which cells are full, before the sweeps of a step.
    pub fn start(&mut self) {
        for (full, f) in self.full.iter_mut().zip(&self.f) {
            *full = f64::from(*f > 0.5);
        }
    }

    /// Water that crosses the faces of one axis in a time.
    pub fn flow(&mut self, f: &Fields, d: usize, dt: f64) {
        let s = f.patch.shape;
        let scale = dt / f.patch.h;
        let (flow, room, planes) = (&f.flow[d], &self.room, &self.planes);
        let t = s.stride[d];
        // The momentum at the ends of the box needs the next faces too.
        let range = faces(s, d).map(|[a, b]| [a - 1, b + 1]);
        let fraction = &self.f;
        each(s, &mut self.wet[d], range, |c, q| {
            let all = flow[q];
            if all == 0. {
                return 0.;
            }
            let (donor, at) = if all > 0. {
                (q - t, c[d] - 1)
            } else {
                (q, c[d])
            };
            if at < -1 || at > s.n[d] as isize {
                return all * fraction[donor].clamp(0., 1.);
            }
            let width = (all.abs() * scale / room[donor].max(1e-12)).clamp(1e-12, 1.);
            let (mut low, mut size) = ([0.; 3], [1.; 3]);
            size[d] = width;
            low[d] = if all > 0. { 1. - width } else { 0. };
            all * planes[donor].share(low, size)
        });
    }

    /// Mean water through the parent's faces under this box.
    pub fn restrict_wet(&self, f: &Fields, d: usize, parent: &mut Self, outer: Shape) {
        let (p, s) = (&f.patch, f.patch.shape);
        let (a, b) = (s.stride[(d + 1) % 3], s.stride[(d + 2) % 3]);
        let high = |e: usize| p.high[e] as isize + isize::from(e == d);
        let range = std::array::from_fn(|e| [p.low[e] as isize, high(e)]);
        let wet = &self.wet[d];
        each(outer, &mut parent.wet[d], range, |c, _| {
            let q = s.at(std::array::from_fn(|e| 2 * (c[e] - p.low[e] as isize)));
            0.25 * (wet[q] + wet[q + a] + wet[q + b] + wet[q + a + b])
        });
    }

    /// Move the water along one axis. Full cells stay full although the other
    /// axes take part of the flow. Over all three sweeps the volume of the
    /// water does not change. Follows Weymouth and Yue, J. Comput. Phys. 229
    /// (2010). The fractions around the box follow later.
    pub fn sweep(&mut self, f: &Fields, d: usize, dt: f64) {
        let (s, t) = (f.patch.shape, f.patch.shape.stride[d]);
        let scale = dt / f.patch.h;
        std::mem::swap(&mut self.f, &mut self.last);
        let (last, full, room, wet) = (&self.last, &self.full, &self.room, &self.wet[d]);
        each(s, &mut self.f, cells(s, 0), |_, q| {
            if room[q] <= 0. {
                return last[q];
            }
            let all = f.flow[d][q + t] - f.flow[d][q];
            last[q] + scale / room[q] * (wet[q] - wet[q + t] + full[q] * all)
        });
    }

    /// Move the momentum with the water and the air along one axis. `light` is
    /// [Fields::light] for the density of water. The pressure moves the same
    /// masses, or the two would not balance next to bodies.
    pub fn carry(&mut self, f: &mut Fields, light: &[Vec<f64>; 3], e: usize, air: f64, dt: f64) {
        let (s, t) = (f.patch.shape, f.patch.shape.stride[e]);
        let scale = dt / f.patch.h;
        let mut next = std::mem::take(&mut f.next);
        let mut carried = std::mem::take(&mut self.carried);
        for (d, next) in next.iter_mut().enumerate() {
            let (back, u, light) = (s.stride[d], &f.u[d], &light[d]);
            // Mass of the fluid of a face in parts of a cell of water.
            let mass = |f: &[f64], q: usize| {
                let whole = 0.5 * (density(f[q - back], air) + density(f[q], air));
                if light[q] > 0. {
                    whole / light[q]
                } else {
                    whole
                }
            };
            let flux = |q: usize| air * f.flow[e][q] + (1. - air) * self.wet[e][q];
            let fields = &*f;
            // Mass through the low side of the fluid of a face.
            let through = |q: usize| {
                if e == d {
                    0.5 * (flux(q - t) + flux(q))
                } else {
                    0.5 * (flux(q - back) + flux(q))
                }
            };
            let speed = |flow: f64, q: usize| {
                let donor = if flow > 0. { q - t } else { q };
                let part = (flow.abs() * scale / mass(&self.last, donor)).min(1.);
                limited(
                    part,
                    flow,
                    [u[q - 2 * t], u[q - t], u[q], u[q + t]],
                    light[q - t] != 1. || light[q] != 1.,
                )
            };
            let mut range = faces(s, d);
            range[e][1] += 1;
            each(s, &mut carried, range, |_, q| {
                let flow = through(q);
                flow * speed(flow, q)
            });
            let carried = &carried;
            each(s, next, faces(s, d), |_, q| {
                if fields.give[d][q] <= 0. {
                    return u[q];
                }
                // The mass that the sweep adds keeps the speed of the face.
                let (low, high) = (through(q), through(q + t));
                let gain = carried[q] - carried[q + t] - (low - high) * u[q];
                // More may pass a sliver than it holds. Less mass than what came
                // in would give speeds beyond those around the face.
                let came = scale * (low.max(0.) - high.min(0.));
                u[q] + scale * gain / mass(&self.f, q).max(came)
            });
        }
        self.carried = carried;
        f.next = next;
        std::mem::swap(&mut f.u, &mut f.next);
    }

    /// Change of the speeds by the viscosity.
    pub fn rub(&self, f: &mut Fields, dt: f64) {
        let s = f.patch.shape;
        let scale = dt / (f.patch.h * f.patch.h);
        let mut next = std::mem::take(&mut f.next);
        for (d, next) in next.iter_mut().enumerate() {
            let (back, u, open, nu) = (s.stride[d], &f.u[d], &f.open[d], &f.nu);
            let fields = &*f;
            each(s, next, faces(s, d), |_, q| {
                if fields.give[d][q] <= 0. {
                    return u[q];
                }
                let mut gain = 0.;
                for (e, &t) in s.stride.iter().enumerate() {
                    if e == d {
                        let pull =
                            |q: usize| 2. * both(open[q], open[q + t]) * nu[q] * (u[q + t] - u[q]);
                        gain += pull(q) - pull(q - t);
                        continue;
                    }
                    let (w, side) = (&fields.u[e], &fields.open[e]);
                    let pull = |q: usize| {
                        let nu = 0.25 * (nu[q - back - t] + nu[q - t] + nu[q - back] + nu[q]);
                        both(open[q - t], open[q])
                            * both(side[q - back], side[q])
                            * nu
                            * (u[q] - u[q - t] + w[q] - w[q - back])
                    };
                    gain += pull(q + t) - pull(q);
                }
                u[q] + scale * fields.light[d][q] * gain
            });
        }
        f.next = next;
        std::mem::swap(&mut f.u, &mut f.next);
    }

    /// Weight of the surface at a height, for a difference of density.
    fn weight(&self, f: &Fields, set: &FlowSurface, q: usize, t: usize, c: [isize; 3]) -> f64 {
        // A flat surface gets the same height everywhere.
        let (mut sum, mut count) = (0., 0.);
        for (q, back) in [(q - t, t), (q, 0)] {
            let p = &self.planes[q];
            if p.n != [0.; 3] {
                let low = if back == f.patch.shape.stride[2] {
                    1
                } else {
                    0
                };
                sum += height(f, set, (c[2] - low) as f64 + p.foot()[2]);
                count += 1.;
            }
        }
        let z = if count > 0. {
            sum / count
        } else if t == f.patch.shape.stride[2] {
            height(f, set, c[2] as f64)
        } else {
            height(f, set, c[2] as f64 + 0.5)
        };
        -set.gravity_m_s2 * z
    }

    /// The same for a side that touches the parent.
    pub fn joint_weight(
        &self,
        f: &Fields,
        outer: &Self,
        parent: &Fields,
        set: &FlowSurface,
        j: &Joint,
    ) -> f64 {
        let (mut sum, mut count) = (0., 0.);
        let layer = |f: &Fields, q: usize| (q / f.patch.shape.stride[2]) as f64 - PAD as f64;
        let own = j.cells.iter().map(|&q| (self, f, q));
        for (w, f, q) in own.chain([(outer, parent, j.outer)]) {
            let p = &w.planes[q];
            if p.n != [0.; 3] {
                sum += height(f, set, layer(f, q) + p.foot()[2]);
                count += 1.;
            }
        }
        let z = if count > 0. {
            sum / count
        } else if j.axis == 2 {
            height(f, set, layer(f, j.faces[0]))
        } else {
            height(parent, set, layer(parent, j.outer) + 0.5)
        };
        -set.gravity_m_s2 * z
    }

    /// Density at the faces for the present fractions.
    pub fn load(&mut self, f: &mut Fields, air: f64) {
        let s = f.patch.shape;
        for d in 0..3 {
            let t = s.stride[d];
            let (fraction, give) = (&self.f, &self.give[d]);
            each(s, &mut f.give[d], faces(s, d), |_, q| {
                2. * give[q] / (density(fraction[q - t], air) + density(fraction[q], air))
            });
        }
    }

    /// Weight of the surface at the faces for the present fractions.
    pub fn weigh(&mut self, f: &Fields, set: &FlowSurface, air: f64) {
        let s = f.patch.shape;
        for d in 0..3 {
            let t = s.stride[d];
            let give = &self.give[d];
            let mut jump = std::mem::take(&mut self.jump[d]);
            each(s, &mut jump, faces(s, d), |c, q| {
                let change = density(self.f[q], air) - density(self.f[q - t], air);
                if change == 0. || give[q] <= 0. {
                    return 0.;
                }
                change * self.weight(f, set, q, t, c)
            });
            self.jump[d] = jump;
        }
    }

    /// Pressure over the density of water in a cell, with the weight of the
    /// water above it.
    pub fn whole_pressure(&self, f: &Fields, set: &FlowSurface, air: f64, q: usize) -> f64 {
        let z = (q / f.patch.shape.stride[2]) as f64 - PAD as f64 + 0.5;
        f.p[q] - density(self.f[q], air) * set.gravity_m_s2 * height(f, set, z)
    }
}

#[inline(always)]
fn both(a: f64, b: f64) -> f64 {
    if a * b > 0. { 0.5 * (a + b) } else { 0. }
}

/// Mean speed of the fluid that passes from `l1` to `r1`, which is `part` of
/// that of its donor. Third order where the speed is smooth, and without new
/// extremes. Follows Leonard, Comput. Methods Appl. Mech. Eng. 88 (1991).
#[inline(always)]
fn limited(part: f64, flow: f64, [l2, l1, r1, r2]: [f64; 4], cut: bool) -> f64 {
    let pick = |a: f64, b: f64| if flow > 0. { a } else { b };
    let (far, own, next) = (pick(l2, r2), pick(l1, r1), pick(r1, l1));
    let (back, ahead) = (own - far, next - own);
    let (b, a, rest) = (back.abs(), ahead.abs(), 1. - part);
    let size = rest * ((2. - part) * a + (1. + part) * b) / 6.;
    // The steep limit also avoids new extremes. But next to cells that a body
    // cuts, tiny differences would double with each step, however short.
    let steep = rest / part.max(1e-12);
    let size = size.min(a).min(b * if cut { steep.min(2.) } else { steep });
    let sign = 0.5 * (1f64.copysign(back) + 1f64.copysign(ahead));
    own + sign * size
}
