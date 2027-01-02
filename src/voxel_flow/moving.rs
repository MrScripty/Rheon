//! Bodies that move through the boxes.
//!
//! The openings follow from the distance to each body at the middle of a
//! step. The covered part of a side moves with the body. So the flow through
//! the open and the covered part of all sides of a cell adds up to zero, and
//! a body that only moves neither takes nor gives volume.
use super::{
    FlowError, FlowLoad, FlowMotion, FlowPose,
    body::{Body, Push, SLIT, hide, mass_of},
    fields::Fields,
    floating::Free,
    grid::{self, End, PAD, Patch},
    shape::{Shape, cube, square},
};
use crate::{
    CollisionMesh,
    parallel::{for_each_row_of, map_costly},
};

/// Cells that a point of a body may move per step, summed over the axes.
pub(super) const MOST: f64 = 0.5;
/// Cells around a body that its motion changes.
const ROOM: f64 = 3.;

pub(super) struct Mover {
    pub shape: Shape,
    pub pose: FlowPose,
    /// Speeds at the end of the last step.
    pub motion: FlowMotion,
    /// Speeds at the end of the time that the next step may take.
    pub target: FlowMotion,
    started: bool,
    /// What the water needs to move the body itself.
    pub free: Option<Free>,
}

pub(super) fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|d| {
        let (e, f) = ((d + 1) % 3, (d + 2) % 3);
        a[e] * b[f] - a[f] * b[e]
    })
}

impl FlowPose {
    /// Place in the tank of a point of the mesh.
    pub fn place_of(&self, x: [f64; 3]) -> [f64; 3] {
        let row = |d: usize| (0..3).map(|e| self.turn[d][e] * x[e]).sum::<f64>();
        std::array::from_fn(|d| self.place_m[d] + row(d))
    }

    fn back(&self, x: [f64; 3]) -> [f64; 3] {
        let arm: [f64; 3] = std::array::from_fn(|d| x[d] - self.place_m[d]);
        std::array::from_fn(|e| (0..3).map(|d| self.turn[d][e] * arm[d]).sum())
    }

    /// The pose after a time at constant speeds.
    pub fn after(&self, motion: &FlowMotion, time: f64) -> Self {
        let spin = motion.spin_rad_s;
        let rate = spin.iter().map(|v| v * v).sum::<f64>().sqrt();
        let mut next = *self;
        for d in 0..3 {
            next.place_m[d] += time * motion.velocity_m_s[d];
        }
        if rate > 0. {
            let axis = spin.map(|v| v / rate);
            let (sin, cos) = (rate * time).sin_cos();
            for e in 0..3 {
                let v: [f64; 3] = std::array::from_fn(|d| self.turn[d][e]);
                let along: f64 = (0..3).map(|d| axis[d] * v[d]).sum();
                let side = cross(axis, v);
                for d in 0..3 {
                    next.turn[d][e] = cos * v[d] + sin * side[d] + (1. - cos) * along * axis[d];
                }
            }
        }
        next
    }

    /// Whether the axes of the mesh stay perpendicular and right-handed.
    pub(super) fn valid(&self) -> bool {
        let t = &self.turn;
        let row = cross(t[0], t[1]);
        let product = |a: usize, b: usize| (0..3).map(|d| t[a][d] * t[b][d]).sum::<f64>();
        self.place_m.iter().all(|v| v.is_finite())
            && (0..3).all(|a| (product(a, a) - 1.).abs() < 1e-6 && (row[a] - t[2][a]).abs() < 1e-6)
    }
}

impl FlowMotion {
    fn towards(&self, other: &Self, part: f64) -> Self {
        let mix = |a: [f64; 3], b: [f64; 3]| std::array::from_fn(|d| a[d] + part * (b[d] - a[d]));
        Self {
            velocity_m_s: mix(self.velocity_m_s, other.velocity_m_s),
            spin_rad_s: mix(self.spin_rad_s, other.spin_rad_s),
        }
    }

    pub(super) fn at(&self, pose: &FlowPose, x: [f64; 3]) -> [f64; 3] {
        let arm = std::array::from_fn(|d| x[d] - pose.place_m[d]);
        let turning = cross(self.spin_rad_s, arm);
        std::array::from_fn(|d| self.velocity_m_s[d] + turning[d])
    }
}

/// Cells from the first to before the second number, also around the box.
pub(super) type Region = [[isize; 2]; 3];

impl Patch {
    /// All cells of the box.
    pub fn whole(&self) -> Region {
        self.shape.n.map(|n| [0, n as isize])
    }

    /// The part of a region that lies in the box.
    pub fn within(&self, region: Region) -> Region {
        std::array::from_fn(|d| region[d].map(|v| v.clamp(0, self.shape.n[d] as isize)))
    }
}

pub(super) fn join(a: Option<Region>, b: Option<Region>) -> Option<Region> {
    let (Some(a), Some(b)) = (a, b) else {
        return a.or(b);
    };
    Some(std::array::from_fn(|d| {
        [a[d][0].min(b[d][0]), a[d][1].max(b[d][1])]
    }))
}

impl Mover {
    pub fn new(mesh: &CollisionMesh, h: f64) -> Self {
        Self {
            shape: Shape::new(mesh, h),
            pose: FlowPose::default(),
            motion: FlowMotion::default(),
            target: FlowMotion::default(),
            started: false,
            free: None,
        }
    }

    fn corners(&self, pose: &FlowPose) -> [[f64; 3]; 8] {
        let b = self.shape.bounds();
        std::array::from_fn(|k| pose.place_of([b[0][k & 1], b[1][k >> 1 & 1], b[2][k >> 2]]))
    }

    /// Largest speed of its points, summed over the axes.
    pub fn fastest(&self) -> f64 {
        let corners = self.corners(&self.pose);
        let target = if self.free.is_some() {
            self.motion
        } else {
            self.target
        };
        let all = [self.motion, target].map(|motion| {
            let speed = |x| motion.at(&self.pose, x).map(f64::abs).iter().sum();
            corners.map(speed).into_iter().fold(0., f64::max)
        });
        all[0].max(all[1])
    }

    /// Pose after some more time with the present speeds.
    pub fn pose_after(&self, time: f64) -> FlowPose {
        match &self.free {
            Some(free) => free.after(&self.pose, time),
            None => self.pose.after(&self.motion, time),
        }
    }

    /// Move over a step that takes a part of its longest time. The speeds
    /// change evenly. So the jump of the speeds between steps fits the time
    /// of each step, and with it the force. Returns the pose for the openings,
    /// in the middle of the step or `late` at its end.
    fn walk(&mut self, dt: f64, part: f64, late: bool) -> FlowPose {
        if dt == 0. || self.drift(dt) {
            return self.pose;
        }
        let start = if self.started {
            self.motion
        } else {
            self.target
        };
        self.started = true;
        if late {
            // The water moves with the old speeds, and so does the body.
            self.pose = self.pose.after(&start, dt);
            self.motion = start.towards(&self.target, part);
            return self.pose;
        }
        self.motion = start.towards(&self.target, part);
        let middle = self
            .pose
            .after(&start.towards(&self.motion, 0.25), 0.5 * dt);
        self.pose = self.pose.after(&start.towards(&self.motion, 0.5), dt);
        middle
    }

    /// Part of a box that the body can change.
    pub fn region(&self, pose: &FlowPose, f: &Fields) -> Option<Region> {
        let corners = self.corners(pose);
        let p = &f.patch;
        let pad = PAD as isize;
        let region: Region = std::array::from_fn(|d| {
            let all = corners.map(|c| (c[d] - p.origin[d]) / p.h);
            let low = all.iter().fold(f64::MAX, |m, v| m.min(*v)) - ROOM;
            let high = all.iter().fold(f64::MIN, |m, v| m.max(*v)) + ROOM;
            let most = p.shape.n[d] as isize + pad;
            [
                (low.floor() as isize).clamp(-pad, most),
                (high.ceil() as isize).clamp(-pad, most),
            ]
        });
        region.iter().all(|[a, b]| a < b).then_some(region)
    }
}

/// Openings without the moving bodies.
struct Base {
    open: [Vec<f64>; 3],
    give: [Vec<f64>; 3],
    volume: Vec<f64>,
    #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
    light: [Vec<f64>; 3],
}

pub(super) struct Moving {
    pub movers: Vec<Mover>,
    base: Vec<Base>,
    /// What each box holds of the moving bodies.
    pub bodies: Vec<Body>,
    regions: Vec<Option<Region>>,
    /// Places of the last openings.
    poses: Vec<FlowPose>,
    /// Number of the moving body whose speed each side has, from one on.
    pub owner: Vec<[Vec<u8>; 3]>,
    /// Change of the mean pressure during a step.
    change: Vec<Vec<f64>>,
    /// Whether the openings belong to the end of a step, as with water.
    late: bool,
    /// Friction on all bodies in the last step, if it acts before they move.
    pub drag: Vec<FlowLoad>,
    /// Number of the first moving body.
    pub first: usize,
}

/// Covered parts of the sides of the cells of a region.
struct Cover {
    region: Region,
    size: [usize; 3],
    parts: [Vec<f64>; 3],
    /// Distance of the middle of each cell.
    middle: Vec<f64>,
    /// Covered part of each cell, if the flow needs it.
    solid: Vec<f64>,
}

impl Cover {
    /// The region has one more layer for the high sides of its last cells.
    fn new(mover: &Mover, pose: &FlowPose, f: &Fields, region: Region) -> Self {
        let p = &f.patch;
        let size: [usize; 3] = std::array::from_fn(|d| (region[d][1] - region[d][0] + 1) as usize);
        let more = size.map(|n| n + 1);
        let place = |c: [usize; 3], half: f64| {
            let x = std::array::from_fn(|d| {
                p.origin[d] + p.h * (region[d][0] as f64 + c[d] as f64 + half)
            });
            mover.shape.distance(pose.back(x))
        };
        let mut nodes = vec![0.; more.iter().product()];
        for_each_row_of(&mut nodes, more[0] * more[1], |k, plane| {
            for (q, v) in plane.iter_mut().enumerate() {
                *v = place([q % more[0], q / more[0], k], 0.);
            }
        });
        let stride = [1, more[0], more[0] * more[1]];
        let layer = size[0] * size[1];
        let parts = std::array::from_fn(|d| {
            let (a, b) = (stride[(d + 1) % 3], stride[(d + 2) % 3]);
            let mut part = vec![0.; layer * size[2]];
            for_each_row_of(&mut part, layer, |k, plane| {
                for (q, v) in plane.iter_mut().enumerate() {
                    let n = q % size[0] + stride[1] * (q / size[0]) + stride[2] * k;
                    *v = 1. - square([nodes[n], nodes[n + a], nodes[n + a + b], nodes[n + b]]);
                }
            });
            part
        });
        let mut solid = vec![
            0.;
            if f.volume.is_empty() {
                0
            } else {
                layer * size[2]
            }
        ];
        for_each_row_of(&mut solid, layer, |k, plane| {
            for (q, v) in plane.iter_mut().enumerate() {
                let n = q % size[0] + stride[1] * (q / size[0]) + stride[2] * k;
                *v = 1.
                    - cube(std::array::from_fn(|t| {
                        nodes[n + (t & 1) + (t >> 1 & 1) * stride[1] + (t >> 2) * stride[2]]
                    }));
            }
        });
        let mut middle = vec![0.; layer * size[2]];
        for_each_row_of(&mut middle, layer, |k, plane| {
            for (q, v) in plane.iter_mut().enumerate() {
                *v = place([q % size[0], q / size[0], k], 0.5);
            }
        });
        Self {
            region,
            size,
            parts,
            middle,
            solid,
        }
    }

    fn at(&self, c: [isize; 3]) -> usize {
        let c: [usize; 3] = std::array::from_fn(|d| (c[d] - self.region[d][0]) as usize);
        c[0] + self.size[0] * (c[1] + self.size[1] * c[2])
    }
}

/// Visit the places of a region in parallel, as rows along X.
pub(super) fn each_row<T: Send>(
    f: [usize; 3],
    r: Region,
    values: &mut [T],
    change: impl Fn([isize; 3], &mut [T]) + Sync,
) {
    let pad = PAD as isize;
    let plane = f[0] * f[1];
    let [a, b] = r[2].map(|k| (k + pad) as usize * plane);
    for_each_row_of(&mut values[a..b], plane, |k, out| {
        for j in r[1][0]..r[1][1] {
            let start = (j + pad) as usize * f[0];
            let [low, high] = r[0].map(|i| start + (i + pad) as usize);
            change([r[0][0], j, r[2][0] + k as isize], &mut out[low..high]);
        }
    });
}

/// Lists of the layers of a region, one after the other.
pub(super) fn each_plane<T: Send>(
    r: Region,
    fill: impl Fn(isize, &mut Vec<T>) + Sync,
) -> Vec<Vec<T>> {
    map_costly((r[2][1] - r[2][0]).max(0) as usize, |k| {
        let mut all = Vec::new();
        fill(r[2][0] + k as isize, &mut all);
        all
    })
}

impl Moving {
    pub fn new(levels: &mut [Fields], movers: Vec<Mover>, first: usize) -> Self {
        let shapes: Vec<_> = levels.iter().map(|f| f.patch.shape).collect();
        let base = levels.iter_mut().map(|f| {
            f.carry = std::array::from_fn(|_| vec![0.; f.p.len()]);
            if f.patch.ends.as_flattened().contains(&End::Parent) {
                f.join(shapes[f.patch.parent]);
            }
            Base {
                open: f.open.clone(),
                give: f.give.clone(),
                volume: f.volume.clone(),
                #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
                light: f.light.clone(),
            }
        });
        Self {
            base: base.collect(),
            bodies: levels.iter().map(|_| Body::default()).collect(),
            change: levels.iter().map(|f| vec![0.; f.p.len()]).collect(),
            owner: levels
                .iter()
                .map(|f| std::array::from_fn(|_| vec![0; f.p.len()]))
                .collect(),
            regions: vec![None; levels.len()],
            poses: movers.iter().map(|m| m.pose).collect(),
            movers,
            late: !levels[0].volume.is_empty(),
            drag: Vec::new(),
            first,
        }
    }

    /// Take the bodies out of the boxes, for the lists of the fixed ones.
    #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
    pub fn lift(&self, levels: &mut [Fields]) {
        for (f, base) in levels.iter_mut().zip(&self.base) {
            for d in 0..3 {
                f.open[d].copy_from_slice(&base.open[d]);
                f.give[d].copy_from_slice(&base.give[d]);
                f.light[d].copy_from_slice(&base.light[d]);
            }
            f.volume.copy_from_slice(&base.volume);
        }
    }

    /// Put them back to their last places. Speeds inside of the bodies change.
    #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
    pub fn restore(&mut self, levels: &mut [Fields]) {
        for l in (0..levels.len()).rev() {
            let (a, finer) = levels.split_at_mut(l + 1);
            let (a, f) = a.split_at_mut(l);
            let poses = self.poses.clone();
            self.place(l, &mut f[0], a, finer, &poses);
        }
    }

    /// Volumes of the cells of a box without the moving bodies.
    #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
    pub fn volumes(&self, l: usize) -> &[f64] {
        &self.base[l].volume
    }

    /// Cells that the part of a body in a box may have in any pose.
    #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
    pub fn room(&self, mover: usize, f: &Fields) -> usize {
        let sides = self.movers[mover].shape.bounds().map(|[a, b]| b - a);
        let across = sides.iter().map(|v| v * v).sum::<f64>().sqrt();
        let most = (across / f.patch.h + 2. * ROOM) as usize + 2;
        f.patch
            .shape
            .n
            .iter()
            .map(|n| most.min(n + 2 * PAD))
            .product()
    }

    /// Move the bodies over a step. Returns the changed part of each box and
    /// the part of each body, for the middle of the step.
    #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
    pub fn walk(
        &mut self,
        levels: &[Fields],
        dt: f64,
        part: f64,
    ) -> Vec<(Option<Region>, Vec<Option<Region>>)> {
        let movers = self.movers.iter_mut();
        self.poses = movers.map(|m| m.walk(dt, part, self.late)).collect();
        let each = levels.iter().zip(&mut self.regions).map(|(f, last)| {
            let bodies = self.movers.iter().zip(&self.poses);
            let all: Vec<_> = bodies.map(|(m, pose)| m.region(pose, f)).collect();
            let now = all.iter().copied().fold(None, join);
            let dirty = join(now, *last);
            *last = now;
            (dirty, all)
        });
        each.collect()
    }

    pub fn poses(&self) -> &[FlowPose] {
        &self.poses
    }

    /// Longest step for which no body moves too far.
    pub fn longest(&self, levels: &[Fields]) -> f64 {
        let each = self.movers.iter().flat_map(|m| {
            let speed = m.fastest();
            let within = levels.iter().filter(|f| m.region(&m.pose, f).is_some());
            within.map(move |f| MOST * f.patch.h / speed)
        });
        each.fold(f64::INFINITY, f64::min)
    }

    /// Set the openings for the middle of a step. Then move the bodies to its
    /// end.
    pub fn advance(&mut self, levels: &mut [Fields], fixed: &[Body], dt: f64, part: f64) {
        let bodies = self.movers.iter_mut();
        let poses: Vec<FlowPose> = bodies.map(|m| m.walk(dt, part, self.late)).collect();
        for l in (0..levels.len()).rev() {
            let (a, finer) = levels.split_at_mut(l + 1);
            let (a, f) = a.split_at_mut(l);
            self.place(l, &mut f[0], a, finer, &poses);
            fixed[l].extend(&mut f[0]);
            self.bodies[l].extend(&mut f[0]);
            f[0].set_flows();
        }
        self.poses = poses;
    }

    fn place(
        &mut self,
        l: usize,
        f: &mut Fields,
        outer: &[Fields],
        finer: &[Fields],
        poses: &[FlowPose],
    ) {
        let s = f.patch.shape;
        let all: Vec<Option<Region>> = self
            .movers
            .iter()
            .zip(poses)
            .map(|(m, pose)| m.region(pose, f))
            .collect();
        let now = all.iter().copied().fold(None, join);
        let Some(mut dirty) = join(now, self.regions[l]) else {
            return;
        };
        self.regions[l] = now;
        for side in &mut dirty {
            side[1] += 1;
        }
        let base = &self.base[l];
        for d in 0..3 {
            each_row(s.m, dirty, &mut f.open[d], |c, out| {
                let q = s.at(c);
                out.copy_from_slice(&base.open[d][q..][..out.len()]);
            });
            each_row(s.m, dirty, &mut f.carry[d], |_, out| out.fill(0.));
            each_row(s.m, dirty, &mut self.owner[l][d], |_, out| out.fill(0));
        }
        let room = |r: Region| r.map(|[a, b]| [a, b - 1]);
        if !f.volume.is_empty() {
            each_row(s.m, room(dirty), &mut f.volume, |c, out| {
                let q = s.at(c);
                out.copy_from_slice(&base.volume[q..][..out.len()]);
            });
        }
        let mut covers = Vec::new();
        for (id, ((m, pose), region)) in self.movers.iter().zip(poses).zip(all).enumerate() {
            let Some(region) = region else {
                covers.push(None);
                continue;
            };
            let cover = Cover::new(m, pose, f, region);
            if !f.volume.is_empty() {
                each_row(s.m, region, &mut f.volume, |c, out| {
                    for (v, solid) in out.iter_mut().zip(&cover.solid[cover.at(c)..]) {
                        *v = (*v - solid).max(0.);
                    }
                });
            }
            let wide = region.map(|[a, b]| [a, b + 1]);
            let (origin, h) = (f.patch.origin, f.patch.h);
            for d in 0..3 {
                let part = &cover.parts[d];
                let speed = |c: [isize; 3]| {
                    let half = |e: usize| if e == d { 0. } else { 0.5 };
                    let x = std::array::from_fn(|e| origin[e] + h * (c[e] as f64 + half(e)));
                    m.motion.at(pose, x)[d]
                };
                let slip = [0, 1].map(|side| f.patch.ends[d][side] == End::Slip);
                let n = s.n[d] as isize;
                let (open, whole) = (&f.open[d], &base.open[d]);
                each_row(s.m, wide, &mut self.owner[l][d], |c, out| {
                    let (from, q) = (cover.at(c), s.at(c));
                    for (i, v) in out.iter_mut().enumerate() {
                        let at = c[d] + if d == 0 { i as isize } else { 0 };
                        // Nothing passes the sides of the tank.
                        let tank = slip[0] && at <= 0 || slip[1] && at >= n;
                        // The body that covers most of a side moves all of it.
                        let (q, part) = (q + i, part[from + i]);
                        if part > 0. && !tank && part > whole[q] - open[q] {
                            *v = id as u8 + 1;
                        }
                    }
                });
                each_row(s.m, wide, &mut f.open[d], |c, out| {
                    let from = cover.at(c);
                    for (v, part) in out.iter_mut().zip(&part[from..]) {
                        let rest = *v - part;
                        *v = if rest < SLIT { 0. } else { rest };
                    }
                });
                let open = &f.open[d];
                each_row(s.m, wide, &mut f.u[d], |c, out| {
                    let (from, q) = (cover.at(c), s.at(c));
                    for (i, v) in out.iter_mut().enumerate() {
                        if open[q + i] == 0. && part[from + i] > 0. {
                            *v = speed([c[0] + i as isize, c[1], c[2]]);
                        }
                    }
                });
            }
            covers.push(Some(cover));
        }
        let children = finer.iter().filter(|g| g.patch.parent == l);
        for g in children.clone() {
            g.restrict_covered(f, dirty);
            g.restrict_volume(f);
        }
        let ends = |end: End| {
            (0..3).any(|d| {
                let n = s.n[d] as isize;
                f.patch.ends[d][0] == end && dirty[d][0] <= 0
                    || f.patch.ends[d][1] == end && dirty[d][1] >= n
            })
        };
        let (at_wall, at_parent) = (ends(End::Slip), ends(End::Parent));
        if at_parent {
            f.close_joints(&self.base[l].open);
        }
        if at_wall {
            f.mirror_open();
        }
        self.carry(l, f, finer, poses);
        // Faces next to changed ones have other masses too.
        let near = |d: usize| {
            std::array::from_fn(|e| {
                let n = (s.n[e] + usize::from(e == d)) as isize;
                [dirty[e][0] - 1, dirty[e][1] + 1].map(|v| v.clamp(0, n))
            })
        };
        let open = &f.open;
        let hidden = std::array::from_fn(|d| {
            let r: Region = near(d);
            each_row(s.m, r, &mut f.light[d], |c, out| {
                let q = s.at(c);
                for (i, v) in out.iter_mut().enumerate() {
                    *v = mass_of(open, s, d, q + i).map_or(0., |m| 1. / m);
                }
            });
            let light = &f.light[d];
            let given = &base.give[d];
            each_row(s.m, r, &mut f.give[d], |c, out| {
                let q = s.at(c);
                for (i, v) in out.iter_mut().enumerate() {
                    let q = q + i;
                    *v = if given[q] > 0. {
                        open[d][q] * light[q]
                    } else {
                        0.
                    };
                }
            });
            let planes = map_costly((r[2][1] - r[2][0]).max(0) as usize, |k| {
                let mut all = Vec::new();
                for j in r[1][0]..r[1][1] {
                    let q = s.at([r[0][0], j, r[2][0] + k as isize]);
                    let row = q..q + (r[0][1] - r[0][0]) as usize;
                    all.extend(row.filter_map(|q| hide(open, s, d, q)));
                }
                all
            });
            planes.concat()
        });
        let mut body = Body {
            hidden,
            ..Body::default()
        };
        let under: Vec<_> = children.map(|g| &g.patch).collect();
        for (id, cover) in covers.iter().enumerate() {
            let Some(cover) = cover else { continue };
            let (m, pose) = (&self.movers[id], &poses[id]);
            let [x, y, z] = cover.region.map(|[a, b]| [a.max(0), b]);
            let [nx, ny, nz] = s.n.map(|n| n as isize);
            let (y1, x1) = (y[1].min(ny), x[1].min(nx));
            let planes = map_costly((z[1].min(nz) - z[0]).max(0) as usize, |k| {
                let (mut walls, mut pushes) = (Vec::new(), Vec::new());
                for j in y[0]..y1 {
                    for i in x[0]..x1 {
                        let c = [i, j, z[0] + k as isize];
                        let q = cover.at(c);
                        let stride = [1, cover.size[0], cover.size[0] * cover.size[1]];
                        let part: [f64; 3] = std::array::from_fn(|d| {
                            cover.parts[d][q + stride[d]] - cover.parts[d][q]
                        });
                        let size = part.iter().map(|v| v * v).sum::<f64>().sqrt();
                        if size < SLIT || !f.patch.own(&under, c) {
                            continue;
                        }
                        let center: [f64; 3] = std::array::from_fn(|d| {
                            f.patch.origin[d] + (c[d] as f64 + 0.5) * f.patch.h
                        });
                        let at = s.at(c);
                        pushes.push(Push {
                            body: self.first + id,
                            cell: at,
                            center,
                            part,
                        });
                        let open = (0..3).any(|d| f.open[d][at] + f.open[d][at + s.stride[d]] > 0.);
                        if open {
                            let normal = part.map(|v| -v / size);
                            let depth = cover.middle[q];
                            let center = std::array::from_fn(|d| center[d] - depth * normal[d]);
                            let speed = m.motion.at(pose, center);
                            let area = size * f.patch.h * f.patch.h;
                            walls.push(f.wall(
                                self.first + id,
                                c,
                                area,
                                normal,
                                center,
                                speed,
                                &under,
                            ));
                        }
                    }
                }
                (walls, pushes)
            });
            for (walls, pushes) in planes {
                body.walls.extend(walls);
                body.pushes.extend(pushes);
            }
        }
        self.bodies[l] = body;
        if at_parent && l > 0 {
            f.join(outer[f.patch.parent].patch.shape);
        }
    }

    /// Part of a side that bodies cover.
    pub fn covered(&self, l: usize, f: &Fields, d: usize, q: usize) -> f64 {
        self.base[l].open[d][q] - f.open[d][q]
    }

    /// Flow that the bodies carry through the sides of a box at their present
    /// speeds. Closed sides move with a body as a whole. Then its motion also
    /// suits closed pockets.
    fn carry(&self, l: usize, f: &mut Fields, finer: &[Fields], poses: &[FlowPose]) {
        let (s, origin, h) = (f.patch.shape, f.patch.origin, f.patch.h);
        let mut all = None;
        for (id, (m, pose)) in self.movers.iter().zip(poses).enumerate() {
            let Some(region) = m.region(pose, f) else {
                continue;
            };
            all = join(all, Some(region));
            let wide = region.map(|[a, b]| [a, b + 1]);
            for d in 0..3 {
                let (owner, base) = (&self.owner[l][d], &self.base[l].open[d]);
                let open = &f.open[d];
                each_row(s.m, wide, &mut f.carry[d], |c, out| {
                    let start = s.at(c);
                    for (i, v) in out.iter_mut().enumerate() {
                        let q = start + i;
                        if usize::from(owner[q]) == id + 1 {
                            let c = [c[0] + i as isize, c[1], c[2]];
                            let half = |e: usize| if e == d { 0. } else { 0.5 };
                            let at = |e: usize| origin[e] + h * (c[e] as f64 + half(e));
                            let speed = m.motion.at(pose, std::array::from_fn(at));
                            *v = (base[q] - open[q]) * speed[d];
                        }
                    }
                });
            }
        }
        if let Some(region) = all {
            let wide = region.map(|[a, b]| [a, b + 1]);
            for g in finer.iter().filter(|g| g.patch.parent == l) {
                g.restrict_carry(f, wide);
            }
        }
    }

    /// Let the sides and the walls take over new speeds of the bodies.
    pub fn follow(&mut self, levels: &mut [Fields]) {
        for l in (0..levels.len()).rev() {
            let (a, finer) = levels.split_at_mut(l + 1);
            self.carry(l, &mut a[l], finer, &self.poses);
            for w in &mut self.bodies[l].walls {
                let id = w.body - self.first;
                let speed = self.movers[id].motion.at(&self.poses[id], w.center);
                w.moves = [speed; 2];
            }
        }
    }

    /// Parts of the boxes that the bodies may cut at their present places.
    pub fn regions(&self) -> &[Option<Region>] {
        &self.regions
    }

    /// Add the flow of the covered sides to that of each cell.
    pub fn net_flow(&self, l: usize, f: &Fields, out: &mut [f64]) {
        let Some(region) = self.regions[l] else {
            return;
        };
        let s = f.patch.shape;
        let area = f.patch.h * f.patch.h;
        let inside = std::array::from_fn(|d| region[d].map(|v| v.clamp(0, s.n[d] as isize)));
        each_row(s.m, inside, out, |c, out| {
            let start = s.at(c);
            for (i, v) in out.iter_mut().enumerate() {
                let q = start + i;
                let (mut sum, mut open) = (0., 0.);
                for (d, t) in s.stride.into_iter().enumerate() {
                    sum += f.carry[d][q] - f.carry[d][q + t];
                    open += f.open[d][q] + f.open[d][q + t];
                }
                // Bodies that overlap may leave a flow in a closed cell.
                *v = if open > 0. { *v + area * sum } else { 0. };
            }
        });
    }

    /// Add the correction of a stage with its part in the whole step.
    pub fn add_pressure(&mut self, stage: usize, change: &[Vec<f64>], dt: f64) {
        let part = [1. / 6., 2. / 3., 1.][stage] / dt;
        for (sum, change) in self.change.iter_mut().zip(change) {
            for (sum, change) in sum.iter_mut().zip(change) {
                *sum = part * change + if stage == 0 { 0. } else { *sum };
            }
        }
    }

    pub fn take_pressure(&self, levels: &mut [Fields]) {
        for (f, change) in levels.iter_mut().zip(&self.change) {
            for (p, change) in f.p.iter_mut().zip(change) {
                *p += change;
            }
        }
    }

    pub fn check(&self, motion: &FlowMotion) -> Result<(), FlowError> {
        let all = motion.velocity_m_s.iter().chain(&motion.spin_rad_s);
        if all.copied().all(f64::is_finite) {
            Ok(())
        } else {
            Err(FlowError::InvalidSettings)
        }
    }
}

impl Fields {
    /// Four faces towards the parent share one pressure difference. A cell with
    /// hardly any other opening would force its flow on the other three. So
    /// its face moves with the body. `base` holds the openings without bodies.
    fn close_joints(&mut self, base: &[Vec<f64>; 3]) {
        let s = self.patch.shape;
        let ends = self.patch.ends;
        for j in &self.joints {
            let d = j.axis;
            for (&q, &cell) in j.faces.iter().zip(&j.cells) {
                let open = self.open[d][q];
                if open == 0. || open == base[d][q] {
                    continue;
                }
                let c = [
                    cell % s.m[0] - PAD,
                    cell / s.m[0] % s.m[1] - PAD,
                    cell / s.stride[2] - PAD,
                ];
                let mut others = 0.;
                for e in 0..3 {
                    for (end, at, edge) in [(0, cell, 0), (1, cell + s.stride[e], s.n[e] - 1)] {
                        if c[e] != edge || ends[e][end] != End::Parent {
                            others += self.open[e][at];
                        }
                    }
                }
                if others < open {
                    self.open[d][q] = 0.;
                }
            }
        }
    }

    /// Openings of this box for the parent's faces under it, as far as they lie
    /// in a region of the parent.
    fn restrict_covered(&self, parent: &mut Fields, region: Region) {
        let [x, y, z] = &self.open;
        let [a, b, c] = &mut parent.open;
        let (s, t) = (self.patch.shape, parent.patch.shape);
        restrict(&self.patch, [s, t], [x, y, z], [a, b, c], region);
    }

    /// The same for the flow that the bodies carry.
    fn restrict_carry(&self, parent: &mut Fields, region: Region) {
        let [x, y, z] = &self.carry;
        let [a, b, c] = &mut parent.carry;
        let (s, t) = (self.patch.shape, parent.patch.shape);
        restrict(&self.patch, [s, t], [x, y, z], [a, b, c], region);
    }
}

/// Means of four faces of a box for each face of its parent under it.
fn restrict(
    p: &Patch,
    [s, t]: [grid::Shape; 2],
    from: [&Vec<f64>; 3],
    to: [&mut Vec<f64>; 3],
    region: Region,
) {
    for (d, (from, to)) in from.into_iter().zip(to).enumerate() {
        let (a, b) = (s.stride[(d + 1) % 3], s.stride[(d + 2) % 3]);
        let range: Region = std::array::from_fn(|e| {
            let high = p.high[e] + usize::from(e == d);
            region[e].map(|v| v.clamp(p.low[e] as isize, high as isize))
        });
        each_row(t.m, range, to, |c, out| {
            let q = s.at(std::array::from_fn(|e| 2 * (c[e] - p.low[e] as isize)));
            for (i, v) in out.iter_mut().enumerate() {
                let q = q + 2 * i;
                *v = 0.25 * (from[q] + from[q + a] + from[q + b] + from[q + a + b]);
            }
        });
    }
}
