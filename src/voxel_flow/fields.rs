//! Speeds and pressures of one box, and how it exchanges them with others.
use super::{
    FlowSettings,
    grid::{Blend, End, PAD, Patch, Shape},
};
use crate::parallel::for_each_row_of;

/// Side of a cell of the parent at the end of a box, with the four cells and
/// faces behind it. All of them share one pressure difference, unless a body
/// cuts the cells.
pub(super) struct Joint {
    pub outer: usize,
    pub cells: [usize; 4],
    pub faces: [usize; 4],
    /// Sign of the direction from the parent into the box.
    pub inward: f64,
    /// Parts of the faces in the change of the flow through the side.
    pub share: [f64; 4],
    /// Sum of that change over the faces, in parts of one open face.
    pub ease: f64,
    /// How far each cell has a pressure of its own here, from 0 to 1.
    pub apart: f64,
    pub axis: usize,
}

pub(super) struct Fields {
    pub patch: Patch,
    /// Open part of the low side of each cell.
    pub open: [Vec<f64>; 3],
    /// Fluid part of each cell. Only flows with a surface need it.
    pub volume: Vec<f64>,
    /// Change of speed per pressure difference, in parts of that in open
    /// fluid. Zero where the speed is given.
    pub give: [Vec<f64>; 3],
    /// Inverse of the mass that moves with a face, in parts of a cell.
    pub light: [Vec<f64>; 3],
    pub u: [Vec<f64>; 3],
    pub old: [Vec<f64>; 3],
    pub next: [Vec<f64>; 3],
    /// Volume flow per area of a full side.
    pub flow: [Vec<f64>; 3],
    /// The same through the parts that moving bodies cover. Empty without
    /// such bodies.
    pub carry: [Vec<f64>; 3],
    /// Pressure over density.
    pub p: Vec<f64>,
    /// Kinematic viscosity with that of the eddies.
    pub nu: Vec<f64>,
    /// Whether some faces are covered or partly covered by a body.
    pub cut: bool,
    pub joints: Vec<Joint>,
    /// Rate of turning, and distance in Y and Z of the first values of the
    /// fields from the axis.
    pub turn: f64,
    pub arm: [f64; 2],
}

impl Fields {
    /// Without a `stream` the fluid starts at rest.
    pub fn new(p: &Patch, settings: &FlowSettings, stream: bool) -> Self {
        let len = p.shape.len();
        let zero = || std::array::from_fn(|_| vec![0.; len]);
        let one = || std::array::from_fn(|_| vec![1.; len]);
        let mut f = Self {
            patch: p.clone(),
            open: one(),
            volume: vec![1.; if settings.surface.is_some() { len } else { 0 }],
            give: one(),
            light: one(),
            u: zero(),
            old: zero(),
            next: zero(),
            flow: zero(),
            carry: std::array::from_fn(|_| Vec::new()),
            p: vec![0.; len],
            nu: vec![0.; len],
            cut: false,
            joints: Vec::new(),
            turn: 0.,
            arm: [0.; 2],
        };
        if let Some(turn) = settings.turn {
            f.turn = turn.rate_rad_s;
            f.arm = std::array::from_fn(|e| {
                p.origin[e + 1] + (0.5 - PAD as f64) * p.h - turn.center_m[e]
            });
        }
        if stream {
            f.u[0].fill(settings.speed_m_s);
        }
        for d in 0..3 {
            for side in [0, 1] {
                if matches!(p.ends[d][side], End::Inlet | End::Slip) {
                    let mut given = std::mem::take(&mut f.give[d]);
                    f.face_plane(d, side, |q| given[q] = 0.);
                    f.give[d] = given;
                }
            }
        }
        f
    }

    /// Speed of the turning grid at the faces of an axis, for the places
    /// along Y and Z in the fields. It does not change along X or `d`.
    #[inline(always)]
    pub fn solid(&self, d: usize, j: usize, k: usize) -> f64 {
        match d {
            1 => -self.turn * (self.arm[1] + k as f64 * self.patch.h),
            2 => self.turn * (self.arm[0] + j as f64 * self.patch.h),
            _ => 0.,
        }
    }

    /// Find where the box touches its parent. The openings must be known.
    pub fn join(&mut self, parent: Shape) {
        let (p, s) = (&self.patch, self.patch.shape);
        let mut joints = Vec::new();
        for d in 0..3 {
            let (a, b) = ((d + 1) % 3, (d + 2) % 3);
            for high in [false, true] {
                if p.ends[d][usize::from(high)] != End::Parent {
                    continue;
                }
                for v in p.low[b]..p.high[b] {
                    for u in p.low[a]..p.high[a] {
                        let mut c = [0; 3];
                        (c[a], c[b]) = (u, v);
                        c[d] = if high { p.high[d] } else { p.low[d] - 1 };
                        let cells = std::array::from_fn(|t| {
                            let mut q = [0; 3];
                            q[a] = 2 * (u - p.low[a]) + t % 2;
                            q[b] = 2 * (v - p.low[b]) + t / 2;
                            q[d] = if high { s.n[d] - 1 } else { 0 };
                            s.cell(q)
                        });
                        let faces = cells.map(|q| if high { q + s.stride[d] } else { q });
                        let each = faces.map(|q| self.open[d][q] * self.give[d][q]);
                        let ease: f64 = each.iter().sum();
                        let between = [(a, 1), (a, 3), (b, 2), (b, 3)];
                        let between = between.map(|(e, t)| self.open[e][cells[t]]);
                        // A moving body may open closed sides later.
                        let may_open = !self.carry[d].is_empty();
                        if ease > 0. || may_open {
                            joints.push(Joint {
                                outer: parent.cell(c),
                                cells,
                                faces,
                                inward: if high { -1. } else { 1. },
                                share: each.map(|v| if ease > 0. { v / ease } else { 0.25 }),
                                ease,
                                apart: 1. - between.into_iter().fold(1., f64::min),
                                axis: d,
                            });
                        }
                    }
                }
            }
        }
        self.joints = joints;
    }

    /// Use the openings of this box for the parent's faces under it.
    pub fn restrict_open(&self, parent: &mut Fields) {
        let (p, s) = (&self.patch, self.patch.shape);
        for d in 0..3 {
            let (a, b) = ((d + 1) % 3, (d + 2) % 3);
            let size: [usize; 3] =
                std::array::from_fn(|e| p.high[e] - p.low[e] + usize::from(e == d));
            for k in 0..size[2] {
                for j in 0..size[1] {
                    for i in 0..size[0] {
                        let c = [i, j, k];
                        let q = s.cell(c.map(|c| 2 * c));
                        let all = [0, s.stride[a], s.stride[b], s.stride[a] + s.stride[b]];
                        let sum: f64 = all.iter().map(|t| self.open[d][q + t]).sum();
                        let to = parent
                            .patch
                            .shape
                            .cell(std::array::from_fn(|e| p.low[e] + c[e]));
                        parent.open[d][to] = 0.25 * sum;
                    }
                }
            }
        }
    }

    pub fn restrict_volume(&self, parent: &mut Fields) {
        if self.volume.is_empty() {
            return;
        }
        let (p, s) = (&self.patch, self.patch.shape);
        for k in p.low[2]..p.high[2] {
            for j in p.low[1]..p.high[1] {
                for i in p.low[0]..p.high[0] {
                    let c = [i, j, k];
                    let q = s.cell(std::array::from_fn(|d| 2 * (c[d] - p.low[d])));
                    let all = (0..8).map(|k| {
                        self.volume[q + k % 2 + k / 2 % 2 * s.stride[1] + k / 4 * s.stride[2]]
                    });
                    parent.volume[parent.patch.shape.cell(c)] = 0.125 * all.sum::<f64>();
                }
            }
        }
    }

    /// Faces on one end of the box.
    pub fn face_plane(&self, d: usize, side: usize, mut change: impl FnMut(usize)) {
        let s = self.patch.shape;
        let (a, b) = ((d + 1) % 3, (d + 2) % 3);
        for v in 0..s.n[b] {
            for u in 0..s.n[a] {
                let mut q = [0; 3];
                q[a] = u;
                q[b] = v;
                q[d] = side * s.n[d];
                change(s.cell(q));
            }
        }
    }

    /// Mean flow through the faces of the parent under this box.
    pub fn restrict(&self, parent: &mut Fields) {
        let (p, s, t) = (&self.patch, self.patch.shape, parent.patch.shape);
        for d in 0..3 {
            let (a, b) = ((d + 1) % 3, (d + 2) % 3);
            let (sa, sb) = (s.stride[a], s.stride[b]);
            let (u, open) = (&self.u[d], &self.open[d]);
            let size: [usize; 3] = std::array::from_fn(|e| p.high[e] - p.low[e]);
            let whole = &parent.open[d];
            let mut out = std::mem::take(&mut parent.u[d]);
            let coarse = &*parent;
            for_each_row_of(&mut out, t.plane(), |k, plane| {
                let start = k * t.plane();
                let Some(k) = k.checked_sub(PAD + p.low[2]) else {
                    return;
                };
                if k >= size[2] + usize::from(d == 2) {
                    return;
                }
                for j in 0..size[1] + usize::from(d == 1) {
                    let to = t.m[0] * (PAD + p.low[1] + j) + PAD + p.low[0];
                    let from = s.cell([0, 2 * j, 2 * k]);
                    let solid = coarse.solid(d, PAD + p.low[1] + j, PAD + p.low[2] + k);
                    // Speeds of the grid at the four faces.
                    let of = |e: usize| {
                        let more = |x: usize| usize::from(e == x);
                        self.solid(d, PAD + 2 * j + more(1), PAD + 2 * k + more(2))
                    };
                    // One of the two axes is that of the change.
                    let (wa, wb, wc) = (self.solid(d, PAD + 2 * j, PAD + 2 * k), of(a), of(b));
                    let speeds = [wa, wb, wc, wb + wc - wa];
                    for i in 0..size[0] + usize::from(d == 0) {
                        let q = from + 2 * i;
                        let all = [q, q + sa, q + sb, q + sa + sb];
                        let each = all.iter().zip(speeds);
                        let flow: f64 = each.map(|(&q, w)| (u[q] - w) * open[q]).sum();
                        let whole = whole[start + to + i];
                        plane[to + i] = if whole > 0. {
                            solid + 0.25 * flow / whole
                        } else {
                            0.
                        };
                    }
                }
            });
            parent.u[d] = out;
        }
    }

    pub fn restrict_pressure(&self, parent: &mut Fields) {
        let (p, s, t) = (&self.patch, self.patch.shape, parent.patch.shape);
        let size: [usize; 3] = std::array::from_fn(|e| p.high[e] - p.low[e]);
        let fine = &self.p;
        for_each_row_of(&mut parent.p, t.plane(), |k, plane| {
            let Some(k) = k.checked_sub(PAD + p.low[2]).filter(|&k| k < size[2]) else {
                return;
            };
            for j in 0..size[1] {
                let to = t.m[0] * (PAD + p.low[1] + j) + PAD + p.low[0];
                for i in 0..size[0] {
                    let q = s.cell([2 * i, 2 * j, 2 * k]);
                    let mut sum = 0.;
                    for c in 0..8 {
                        sum += fine[q + c % 2 + (c / 2 % 2) * s.stride[1] + c / 4 * s.stride[2]];
                    }
                    plane[to + i] = 0.125 * sum;
                }
            }
        });
    }

    /// Speeds outside of the box where it ends inside of its parent.
    pub fn surround(&mut self, parent: &Fields) {
        let (p, s, t) = (self.patch.clone(), self.patch.shape, parent.patch.shape);
        let pad = PAD as isize;
        for d in 0..3 {
            // Two values of the parent along each axis for every index.
            let maps: [Vec<Blend>; 3] = std::array::from_fn(|e| {
                (-pad..s.n[e] as isize + pad + isize::from(e == d))
                    .map(|i| p.blend(e, i, e == d))
                    .collect()
            });
            let (from, open) = (&parent.u[d], &parent.open[d]);
            let get = |c: [isize; 3]| {
                let [x, y, z] = std::array::from_fn(|e| maps[e][(c[e] + pad) as usize]);
                let (mut sum, mut weight) = (0., 0.);
                for (k, wz) in z {
                    for (j, wy) in y {
                        for (i, wx) in x {
                            let q = t.at([i, j, k]);
                            // Covered faces have no speed of their own.
                            let w = if open[q] > 0. { wx * wy * wz } else { 0. };
                            sum += w * from[q];
                            weight += w;
                        }
                    }
                }
                // The weights of open fluid add up to one without rounding.
                if weight > 0. { sum / weight } else { 0. }
            };
            let ends = p.ends;
            for_each_row_of(&mut self.u[d], s.plane(), |k, plane| {
                let k = k as isize - pad;
                let extra = |e: usize| isize::from(e == d);
                let out = |e: usize, i: isize| {
                    (i < 0 && ends[e][0] == End::Parent)
                        || (i >= s.n[e] as isize + extra(e) && ends[e][1] == End::Parent)
                };
                if k >= s.n[2] as isize + pad + extra(2) {
                    return;
                }
                // Values beyond the walls of the tank come later.
                let valid = |e: usize, i: isize| {
                    (i >= 0 || ends[e][0] == End::Parent)
                        && (i < s.n[e] as isize + extra(e) || ends[e][1] == End::Parent)
                };
                if !valid(2, k) {
                    return;
                }
                for j in -pad..s.n[1] as isize + pad + extra(1) {
                    if !valid(1, j) {
                        continue;
                    }
                    let whole = out(2, k) || out(1, j);
                    let end = s.n[0] as isize + extra(0);
                    let row = s.m[0] as isize * (j + pad) + pad;
                    let mut set = |i: isize| {
                        if valid(0, i) {
                            plane[(row + i) as usize] = get([i, j, k]);
                        }
                    };
                    if whole {
                        (-pad..(end + pad).min(s.m[0] as isize - pad)).for_each(set);
                    } else {
                        (-pad..0).for_each(&mut set);
                        (end..(end + pad).min(s.m[0] as isize - pad)).for_each(set);
                    }
                }
            });
        }
    }

    /// Openings beyond the walls of the tank.
    pub fn mirror_open(&mut self) {
        let mut open = std::mem::take(&mut self.open);
        self.mirrored(|d, to, from| open[d][to] = open[d][from]);
        self.open = open;
    }

    /// Visit the axis and the place of each face beyond the walls of the tank,
    /// with the face that it mirrors. Later ones may mirror earlier ones.
    pub fn mirrored(&self, mut put: impl FnMut(usize, usize, usize)) {
        let s = self.patch.shape;
        for e in 0..3 {
            let (a, b) = ((e + 1) % 3, (e + 2) % 3);
            let n = s.n[e] as isize;
            for side in [0, 1] {
                if self.patch.ends[e][side] != End::Slip {
                    continue;
                }
                for d in 0..3 {
                    for v in 0..s.m[b] {
                        for u in 0..s.m[a] {
                            let at = |i: isize| {
                                let i = (i + PAD as isize) as usize;
                                u * s.stride[a] + v * s.stride[b] + i * s.stride[e]
                            };
                            for i in 0..2 {
                                let (to, from) = match (side, d == e) {
                                    (0, true) => (-1 - i, (i + 1).min(n)),
                                    (0, false) => (-1 - i, i.min(n - 1)),
                                    (_, true) => (n + 1 + i, (n - 1 - i).max(0)),
                                    (_, false) => (n + i, (n - 1 - i).max(0)),
                                };
                                put(d, at(to), at(from));
                            }
                        }
                    }
                }
            }
        }
    }

    /// Whether a position in the fields is a cell of the box.
    #[cfg(all(test, feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
    pub fn inside(&self, q: usize) -> bool {
        let s = self.patch.shape;
        let p = [q % s.m[0], q / s.m[0] % s.m[1], q / s.stride[2]];
        (0..3).all(|d| (PAD..PAD + s.n[d]).contains(&p[d]))
    }

    /// Speeds beyond the walls of the tank.
    pub fn outside(&mut self, speed: f64) {
        let mut u = std::mem::take(&mut self.u);
        self.beyond(speed, |d, to, from, scale, add| {
            u[d][to] = scale * u[d][from] + add;
        });
        self.u = u;
    }

    /// Visit the component and the place of each speed beyond the walls of
    /// the tank, with the speed inside that it follows from, a factor and an
    /// addition. Later ones may follow from earlier ones.
    pub fn beyond(&self, speed: f64, mut put: impl FnMut(usize, usize, usize, f64, f64)) {
        let s = self.patch.shape;
        for e in 0..3 {
            let (a, b) = ((e + 1) % 3, (e + 2) % 3);
            let n = s.n[e] as isize;
            for side in [0, 1] {
                let end = self.patch.ends[e][side];
                if end == End::Parent {
                    continue;
                }
                let (wall, out) = if side == 0 { (0, -1) } else { (n, 1) };
                for d in 0..3 {
                    for v in 0..s.m[b] {
                        for u in 0..s.m[a] {
                            let row = u * s.stride[a] + v * s.stride[b];
                            let mut set = |to: isize, from: isize, scale, add| {
                                let at = |i: isize| row + (i + PAD as isize) as usize * s.stride[e];
                                put(d, at(to), at(from), scale, add);
                            };
                            if d == e {
                                match end {
                                    End::Inlet => (-2..=0).for_each(|i| set(i, i, 0., speed)),
                                    End::Outlet => {
                                        (1..=2).for_each(|i| set(wall + out * i, wall, 1., 0.))
                                    }
                                    _ => {
                                        set(wall, wall, 0., 0.);
                                        for i in 1..=2 {
                                            let inner = (wall - out * i).clamp(0, n);
                                            set(wall + out * i, inner, -1., 0.);
                                        }
                                    }
                                }
                                continue;
                            }
                            for i in 0..2 {
                                let (to, inner) = if side == 0 {
                                    (-1 - i, i)
                                } else {
                                    (n + i, n - 1 - i)
                                };
                                // Fluid that a turning grid passes at the side
                                // of the tank is the stream.
                                let stream = if d == 0 { speed } else { 0. };
                                match end {
                                    End::Inlet => set(to, to, 0., 0.),
                                    End::Slip if self.turn != 0. => set(to, to, 0., stream),
                                    End::Outlet => {
                                        set(to, if side == 0 { 0 } else { n - 1 }, 1., 0.)
                                    }
                                    _ => set(to, inner.clamp(0, n - 1), 1., 0.),
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
