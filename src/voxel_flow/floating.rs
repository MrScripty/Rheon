//! Bodies that the water moves. Their speeds belong to the same equation as
//! the pressure. A pressure on a body changes its speed, and the covered sides
//! then carry another flow. This adds a symmetric term of rank six for each
//! body, so the solver stays the same and light bodies stay stable. Follows
//! Batty and others, ACM Trans. Graph. 26 (2007).
use super::{
    FlowError, FlowMotion, FlowPose,
    fields::Fields,
    moving::{Mover, Moving, cross, each_plane},
};
use crate::CollisionMesh;

/// Mass of a body that the water moves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlowMass {
    pub mass_kg: f64,
    /// Center of the mass in the coordinates of the mesh.
    pub center_m: [f64; 3],
    /// Moments of inertia about that center, along the axes of the mesh.
    pub inertia_kg_m2: [[f64; 3]; 3],
    /// Whether the water moves the body along X, Y and Z and turns it about
    /// them, in the axes of the tank. Otherwise it keeps the speeds of
    /// [super::VoxelFlow::set_motion], which are zero at first.
    pub free: [bool; 6],
}

impl FlowMass {
    /// Mass of a closed mesh that is filled evenly and free to move.
    pub fn solid(mesh: &CollisionMesh, density_kg_m3: f64) -> Self {
        let points = mesh.vertices();
        let (mut volume, mut first, mut second) = (0., [0.; 3], [[0.; 3]; 3]);
        for t in mesh.triangles() {
            let [a, b, c] = t.map(|k| points[k]);
            let n = cross(b, c);
            // Six times the volume of the tetrahedron to the origin.
            let six: f64 = (0..3).map(|d| a[d] * n[d]).sum();
            let sum: [f64; 3] = std::array::from_fn(|d| a[d] + b[d] + c[d]);
            volume += six / 6.;
            for d in 0..3 {
                first[d] += six / 24. * sum[d];
                for e in 0..3 {
                    let own = a[d] * a[e] + b[d] * b[e] + c[d] * c[e];
                    second[d][e] += six / 120. * (own + sum[d] * sum[e]);
                }
            }
        }
        let center = first.map(|v| v / volume);
        let moment = |d: usize, e: usize| second[d][e] - volume * center[d] * center[e];
        let trace: f64 = (0..3).map(|d| moment(d, d)).sum();
        // The sign is that of the order of the corners.
        let density = density_kg_m3 * volume.signum();
        Self {
            mass_kg: density * volume,
            center_m: center,
            inertia_kg_m2: std::array::from_fn(|d| {
                std::array::from_fn(|e| density * (if d == e { trace } else { 0. } - moment(d, e)))
            }),
            free: [true; 6],
        }
    }

    fn valid(&self) -> bool {
        let all = self.inertia_kg_m2.as_flattened().iter();
        let even = (0..9).all(|k| {
            let (a, b) = (
                self.inertia_kg_m2[k / 3][k % 3],
                self.inertia_kg_m2[k % 3][k / 3],
            );
            (a - b).abs() <= 1e-9 * (a.abs() + b.abs())
        });
        all.chain(&self.center_m).all(|v| v.is_finite())
            && self.mass_kg.is_finite()
            && self.mass_kg > 0.
            && even
            && inverse(&self.inertia_kg_m2.map(|r| r.to_vec()), &[0, 1, 2]).is_some()
    }
}

/// Inverse for some rows and columns of a symmetric matrix, or nothing if the
/// matrix is not positive there.
fn inverse(m: &[Vec<f64>], rows: &[usize]) -> Option<Vec<Vec<f64>>> {
    let n = rows.len();
    let mut a: Vec<Vec<f64>> = rows
        .iter()
        .enumerate()
        .map(|(i, &r)| {
            let own = rows.iter().map(|&c| m[r][c]);
            own.chain((0..n).map(|k| f64::from(k == i))).collect()
        })
        .collect();
    for i in 0..n {
        let pivot = a[i][i];
        if pivot.is_nan() || pivot <= 1e-12 * m[rows[i]][rows[i]].abs() {
            return None;
        }
        let row: Vec<f64> = a[i].iter().map(|v| v / pivot).collect();
        for (k, other) in a.iter_mut().enumerate() {
            if k != i {
                let by = other[i];
                for (v, own) in other.iter_mut().zip(&row) {
                    *v -= by * own;
                }
            }
        }
        a[i] = row;
    }
    Some(a.into_iter().map(|row| row[n..].to_vec()).collect())
}

/// Six speeds or forces, along the axes and then about them.
pub(super) type Six = [f64; 6];

/// State of a body that the water moves.
pub(super) struct Free {
    mass: FlowMass,
    /// Force and moment about the center besides gravity and the water.
    pub push: Six,
    /// Velocity of the center and spin.
    pub speed: Six,
    momentum: Six,
}

/// Net flow into a cell for each unit of the six speeds of a body.
#[derive(Clone, Copy)]
pub(super) struct Grip {
    pub cell: usize,
    pub flow: Six,
}

/// How the pressure moves a body.
#[derive(Clone, Default)]
pub(super) struct Coupled {
    /// Number among the moving bodies.
    pub body: usize,
    /// Cells next to the body, box by box.
    pub grips: Vec<Vec<Grip>>,
    /// Change of the speeds for a force of the pressure over the density.
    pub gain: [Six; 6],
}

impl Coupled {
    /// Flow that the speeds send into the cells, for values times them.
    pub fn gather(&self, v: &[Vec<f64>]) -> Six {
        self.gather_by(|l, q| v[l][q])
    }

    pub fn gather_by(&self, v: impl Fn(usize, usize) -> f64) -> Six {
        let mut sum = [0.; 6];
        for (l, grips) in self.grips.iter().enumerate() {
            for g in grips {
                let v = v(l, g.cell);
                for (sum, flow) in sum.iter_mut().zip(g.flow) {
                    *sum += flow * v;
                }
            }
        }
        sum
    }

    /// Change the speeds of the body by sums of [Self::gather] for a pressure
    /// over the density that acts for a time.
    pub fn slow(&self, speed: &mut Six, push: Six, time: f64) {
        for (speed, change) in speed.iter_mut().zip(times(&self.gain, push)) {
            *speed -= time * change;
        }
    }

    /// Add what a pressure does through the body to the flow out of cells.
    pub fn apply(&self, d: &[Vec<f64>], q: &mut [Vec<f64>]) {
        let speed = times(&self.gain, self.gather(d));
        for (grips, q) in self.grips.iter().zip(q) {
            for g in grips {
                q[g.cell] += dot(g.flow, speed);
            }
        }
    }
}

fn dot(a: Six, b: Six) -> f64 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

fn times(m: &[Six; 6], v: Six) -> Six {
    m.map(|row| dot(row, v))
}

fn halves(v: Six) -> [[f64; 3]; 2] {
    [[v[0], v[1], v[2]], [v[3], v[4], v[5]]]
}

fn six(a: [f64; 3], b: [f64; 3]) -> Six {
    [a[0], a[1], a[2], b[0], b[1], b[2]]
}

impl Free {
    fn center(&self, pose: &FlowPose) -> [f64; 3] {
        pose.place_of(self.mass.center_m)
    }

    /// Mass and moments of inertia along the axes of the tank.
    fn matrix(&self, pose: &FlowPose) -> Vec<Vec<f64>> {
        let (t, own) = (&pose.turn, &self.mass.inertia_kg_m2);
        let mut m = vec![vec![0.; 6]; 6];
        for a in 0..3 {
            m[a][a] = self.mass.mass_kg;
            for b in 0..3 {
                let all = (0..9).map(|k| t[a][k / 3] * own[k / 3][k % 3] * t[b][k % 3]);
                m[3 + a][3 + b] = all.sum();
            }
        }
        m
    }

    /// Speeds of the origin of the mesh.
    fn motion(&self, pose: &FlowPose) -> FlowMotion {
        let [velocity, spin] = halves(self.speed);
        let center = self.center(pose);
        let arm = std::array::from_fn(|d| pose.place_m[d] - center[d]);
        let turning = cross(spin, arm);
        FlowMotion {
            velocity_m_s: std::array::from_fn(|d| velocity[d] + turning[d]),
            spin_rad_s: spin,
        }
    }

    /// Take over speeds of the origin of the mesh.
    fn take(&mut self, pose: &FlowPose, motion: &FlowMotion) {
        self.speed = six(motion.at(pose, self.center(pose)), motion.spin_rad_s);
        self.keep(pose);
    }

    /// Note the momentum at a pose for the next step.
    fn keep(&mut self, pose: &FlowPose) {
        let m = self.matrix(pose);
        self.momentum = std::array::from_fn(|a| (0..6).map(|b| m[a][b] * self.speed[b]).sum());
    }

    /// Pose after a time at the present speeds. The center goes straight.
    pub fn after(&self, pose: &FlowPose, time: f64) -> FlowPose {
        let [velocity, spin] = halves(self.speed);
        let turning = FlowMotion {
            velocity_m_s: [0.; 3],
            spin_rad_s: spin,
        };
        let center = self.center(pose);
        let mut next = pose.after(&turning, time);
        let now = self.center(&next);
        for d in 0..3 {
            next.place_m[d] += center[d] + time * velocity[d] - now[d];
        }
        next
    }
}

impl Mover {
    /// Let the water move the body from now on.
    pub fn release(&mut self, mass: FlowMass) -> Result<(), FlowError> {
        if !mass.valid() {
            return Err(FlowError::InvalidSettings);
        }
        let mut free = Free {
            mass,
            push: [0.; 6],
            speed: [0.; 6],
            momentum: [0.; 6],
        };
        free.take(&self.pose, &self.motion);
        self.free = Some(free);
        Ok(())
    }

    /// Center of the mass of a free body.
    #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
    pub fn center(&self) -> Option<[f64; 3]> {
        self.free.as_ref().map(|free| free.center(&self.pose))
    }

    /// Move a free body with its speeds. Returns whether it is one.
    pub fn drift(&mut self, dt: f64) -> bool {
        let Some(free) = &self.free else {
            return false;
        };
        let pose = free.after(&self.pose, dt);
        self.motion = free.motion(&pose);
        self.pose = pose;
        true
    }

    /// Speeds after a step without the force of the pressure, and what this
    /// force changes. `drag` is the friction on the body and its moment about
    /// the origin of the tank, which acted at the place `before`.
    pub fn launch(
        &self,
        before: &FlowPose,
        drag: Six,
        gravity: f64,
        dt: f64,
        part: f64,
    ) -> Option<(Six, [Six; 6])> {
        let free = self.free.as_ref()?;
        let m = free.matrix(&self.pose);
        let rows: Vec<usize> = (0..6).filter(|&k| free.mass.free[k]).collect();
        let center = free.center(before);
        let [force, moment] = halves(drag);
        let arm = cross(center, force);
        let mut push = six(force, std::array::from_fn(|d| moment[d] - arm[d]));
        for (push, more) in push.iter_mut().zip(free.push) {
            *push += more;
        }
        push[2] -= gravity * free.mass.mass_kg;
        // Held speeds go evenly to their targets, as those of other bodies.
        let target = six(
            self.target.at(&self.pose, free.center(&self.pose)),
            self.target.spin_rad_s,
        );
        let mut speed: Six = std::array::from_fn(|k| {
            if free.mass.free[k] {
                0.
            } else {
                free.speed[k] + part * (target[k] - free.speed[k])
            }
        });
        let held = speed;
        let rest: Six = std::array::from_fn(|a| {
            let held: f64 = (0..6).map(|b| m[a][b] * held[b]).sum();
            free.momentum[a] + dt * push[a] - held
        });
        let mut gain = [[0.; 6]; 6];
        let inner = inverse(&m, &rows)?;
        for (&a, row) in rows.iter().zip(inner) {
            for (&b, v) in rows.iter().zip(row) {
                gain[a][b] = v;
                speed[a] += v * rest[b];
            }
        }
        Some((speed, gain))
    }

    /// Set the speeds at the end of a step.
    pub fn settle(&mut self, speed: Six) {
        if let Some(free) = &mut self.free {
            free.speed = speed;
            free.keep(&self.pose);
            self.motion = free.motion(&self.pose);
        }
    }
}

impl Moving {
    /// Cells next to the free bodies, at their present places.
    pub fn grips(&self, levels: &[Fields], body: usize) -> Vec<Vec<Grip>> {
        let mover = &self.movers[body];
        let Some(free) = &mover.free else {
            return Vec::new();
        };
        let center = free.center(&mover.pose);
        let each = levels.iter().enumerate().map(|(l, f)| {
            let Some(region) = mover.region(&mover.pose, f) else {
                return Vec::new();
            };
            let (s, h) = (f.patch.shape, f.patch.h);
            let under = levels.iter().skip(l + 1).map(|g| &g.patch);
            let under: Vec<_> = under.filter(|p| p.parent == l).collect();
            let r: [[isize; 2]; 3] =
                std::array::from_fn(|d| region[d].map(|v| v.clamp(0, s.n[d] as isize)));
            let planes = each_plane(r, |z, all: &mut Vec<Grip>| {
                for y in r[1][0]..r[1][1] {
                    for x in r[0][0]..r[0][1] {
                        let c = [x, y, z];
                        let q = s.at(c);
                        let (mut open, mut closed) = (0., 0.);
                        for (d, t) in s.stride.into_iter().enumerate() {
                            for q in [q, q + t] {
                                open += f.open[d][q];
                                closed += self.covered(l, f, d, q);
                            }
                        }
                        if open <= 0. || closed <= 0. || !f.patch.own(&under, c) {
                            continue;
                        }
                        let mut flow = [0.; 6];
                        for d in 0..3 {
                            let mut next = c;
                            next[d] += 1;
                            for (c, sign) in [(c, h * h), (next, -h * h)] {
                                let unit = self.unit(levels, l, body, d, c, center);
                                for (sum, unit) in flow.iter_mut().zip(unit) {
                                    *sum += sign * unit;
                                }
                            }
                        }
                        if flow != [0.; 6] {
                            all.push(Grip { cell: q, flow });
                        }
                    }
                }
            });
            planes.concat()
        });
        each.collect()
    }

    /// Flow through a side for each unit of the speeds of a body.
    fn unit(
        &self,
        levels: &[Fields],
        l: usize,
        body: usize,
        d: usize,
        c: [isize; 3],
        center: [f64; 3],
    ) -> Six {
        // A finer box decides about the sides that it touches.
        for (k, g) in levels.iter().enumerate().skip(l + 1) {
            let p = &g.patch;
            let within = |e: usize| {
                let high = p.high[e] as isize + isize::from(e == d);
                (p.low[e] as isize..high).contains(&c[e])
            };
            if p.parent != l || !(0..3).all(within) {
                continue;
            }
            let mut sum = [0.; 6];
            for t in 0..4 {
                let mut next: [isize; 3] = std::array::from_fn(|e| 2 * (c[e] - p.low[e] as isize));
                next[(d + 1) % 3] += t % 2;
                next[(d + 2) % 3] += t / 2;
                let part = self.unit(levels, k, body, d, next, center);
                for (sum, part) in sum.iter_mut().zip(part) {
                    *sum += 0.25 * part;
                }
            }
            return sum;
        }
        let f = &levels[l];
        let q = f.patch.shape.at(c);
        if usize::from(self.owner[l][d][q]) != body + 1 {
            return [0.; 6];
        }
        let part = self.covered(l, f, d, q);
        let arm: [f64; 3] = std::array::from_fn(|e| {
            let half = if e == d { 0. } else { 0.5 };
            f.patch.origin[e] + f.patch.h * (c[e] as f64 + half) - center[e]
        });
        let (e, g) = ((d + 1) % 3, (d + 2) % 3);
        let mut flow = [0.; 6];
        flow[d] = part;
        // Speed along d of a turn about the other two axes.
        flow[3 + e] = part * arm[g];
        flow[3 + g] = -part * arm[e];
        flow
    }
}
