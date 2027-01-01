//! Bodies in one box: open parts of the sides, wall friction, loads.
use super::{
    FlowError, FlowLoad,
    fields::Fields,
    grid::{End, PAD, Patch, Shape},
    sides::Sides,
};
use crate::{
    Axis, CollisionMesh, CutCellGeometry, CutCellWall, GridGeometry, cut_cell::Exterior,
    parallel::map_costly,
};
use std::collections::BTreeMap;

/// Distance from the wall to the first speed that sets its friction, in
/// cells. The second one is twice as far away.
const REACH: f64 = 1.5;
/// Smaller openings count as closed.
pub(super) const SLIT: f64 = 1e-4;
/// Walls per parallel task.
const BATCH: usize = 512;

/// All pieces of the surface in one cell on one side of the body.
pub(super) struct Wall {
    pub body: usize,
    /// Cell with the fluid next to the wall.
    pub cell: usize,
    pub area: f64,
    pub normal: [f64; 3],
    pub center: [f64; 3],
    /// Distance to the first point.
    pub reach: f64,
    /// Faces around both points with their weights, for each component.
    pub points: [[Vec<(usize, f64)>; 3]; 2],
    /// Faces that take up the friction, with their parts.
    pub takes: [[(usize, f64); 2]; 3],
    /// Speeds that the turning body would have at both points.
    pub moves: [[f64; 3]; 2],
}

/// What the pressure of a cell pushes on, as parts of a full side.
pub(super) struct Push {
    pub body: usize,
    pub cell: usize,
    pub center: [f64; 3],
    pub part: [f64; 3],
}

#[derive(Default)]
pub(super) struct Body {
    pub walls: Vec<Wall>,
    pub pushes: Vec<Push>,
    /// Covered faces and the open ones next to them.
    pub hidden: [Vec<(usize, Vec<usize>)>; 3],
}

/// Force over density of each wall on the fluid.
#[derive(Default)]
pub(super) struct Friction(pub Vec<[f64; 3]>);

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|d| a[d] * b[d]).sum()
}

fn length(a: [f64; 3]) -> f64 {
    dot(a, a).sqrt()
}

/// Visit the faces of an axis, with `wide` more layers at each end.
fn faces(s: Shape, d: usize, wide: [[usize; 2]; 3], mut visit: impl FnMut([isize; 3])) {
    let range = |e: usize| {
        let [low, high] = wide[e].map(|w| w as isize);
        -low..s.n[e] as isize + high + isize::from(e == d)
    };
    for k in range(2) {
        for j in range(1) {
            for i in range(0) {
                visit([i, j, k]);
            }
        }
    }
}

const INSIDE: [[usize; 2]; 3] = [[0; 2]; 3];

/// Cut geometry of the bodies in a box and in the layers around it.
struct Region {
    grid: GridGeometry,
    cut: CutCellGeometry,
    sides: Option<Sides>,
    /// Number of each of these bodies among all of them.
    ids: Vec<usize>,
    /// Layers of the parent's fluid at each end.
    wide: [[usize; 2]; 3],
}

impl Region {
    /// Nothing if no body reaches the cells that finer boxes leave open.
    fn new(
        p: &Patch,
        finer: &[&Fields],
        meshes: &[&CollisionMesh],
        limit: usize,
    ) -> Result<Option<Self>, FlowError> {
        let wide = p
            .ends
            .map(|e| e.map(|e| if e == End::Parent { PAD } else { 0 }));
        let low = |d: usize| p.origin[d] - wide[d][0] as f64 * p.h;
        let counts: [usize; 3] = std::array::from_fn(|d| p.shape.n[d] + wide[d][0] + wide[d][1]);
        let origin: [f64; 3] = std::array::from_fn(low);
        let mut ids = Vec::new();
        for (id, mesh) in meshes.iter().enumerate() {
            let (a, b) = mesh.bounds();
            let within = |low: [f64; 3], h: f64, n: [usize; 3], d: usize| {
                (low[d]..=low[d] + n[d] as f64 * h).contains(&a[d])
                    && b[d] <= low[d] + n[d] as f64 * h
            };
            let reaches =
                (0..3).all(|d| a[d] < origin[d] + counts[d] as f64 * p.h && b[d] > origin[d]);
            // A box at a wall of the tank holds what passes through it.
            let hidden = finer.iter().any(|f| {
                let q = &f.patch;
                (0..3).all(|d| {
                    let crossed = (a[d] >= q.origin[d] || q.ends[d][0] == End::Slip)
                        && (b[d] <= q.origin[d] + q.shape.n[d] as f64 * q.h
                            || q.ends[d][1] == End::Slip);
                    within(q.origin, q.h, q.shape.n, d) || crossed
                })
            });
            if reaches && !hidden {
                ids.push(id);
            }
        }
        if ids.is_empty() {
            return Ok(None);
        }
        let grid = GridGeometry::new(counts.map(|n| n as u64), [p.h; 3], origin)
            .map_err(|_| FlowError::InvalidGrid)?;
        let exterior = Exterior {
            crossed: p
                .ends
                .map(|e| e.map(|e| matches!(e, End::Slip | End::Parent))),
            outlets: p
                .ends
                .map(|e| e.map(|e| matches!(e, End::Parent | End::Outlet))),
        };
        let some: Vec<&CollisionMesh> = ids.iter().map(|&id| meshes[id]).collect();
        let cut = CutCellGeometry::from_fragmented_bodies(&grid, &some, exterior, limit)?;
        let sides = Sides::new(&cut, limit)?;
        Ok(Some(Self {
            grid,
            cut,
            sides,
            ids,
            wide,
        }))
    }

    /// Cell of the box for a cell of the grid, which may lie outside.
    fn cell(&self, cell: usize) -> [isize; 3] {
        let n = self.grid.counts();
        let c = [cell % n[0], cell / n[0] % n[1], cell / (n[0] * n[1])];
        std::array::from_fn(|d| c[d] as isize - self.wide[d][0] as isize)
    }

    /// Room for fluid in each cell, if the flow needs it.
    fn set_volume(&self, f: &mut Fields) {
        if f.volume.is_empty() {
            return;
        }
        let (s, h) = (f.patch.shape, f.patch.h);
        for (cell, volume) in self.cut.fluid_volumes().iter().enumerate() {
            f.volume[s.at(self.cell(cell))] = volume / (h * h * h);
        }
    }

    fn set_open(&self, f: &mut Fields) {
        let (s, h) = (f.patch.shape, f.patch.h);
        for axis in Axis::ALL {
            let d = axis.index();
            let areas = self.cut.open_areas(axis);
            faces(s, d, self.wide, |c| {
                let at = std::array::from_fn(|e| (c[e] + self.wide[e][0] as isize) as usize);
                let face = self.grid.face_unchecked(axis, at);
                let one = self.sides.as_ref().and_then(|s| s.area_m2(axis, face));
                let open = one.unwrap_or(areas[face]) / (h * h);
                f.open[d][s.at(c)] = if open < SLIT { 0. } else { open.min(1.) };
            });
        }
    }
}

impl Body {
    /// Set the openings of a box. `finer` holds the boxes inside of it.
    pub fn new(
        f: &mut Fields,
        finer: &[&Fields],
        meshes: &[&CollisionMesh],
        limit: usize,
    ) -> Result<Self, FlowError> {
        let region = Region::new(&f.patch, finer, meshes, limit)?;
        if let Some(region) = &region {
            region.set_open(f);
            region.set_volume(f);
            f.cut = true;
        }
        for finer in finer.iter().filter(|finer| finer.cut) {
            finer.restrict_open(f);
            finer.restrict_volume(f);
            f.cut = true;
        }
        if !f.cut {
            return Ok(Self::default());
        }
        f.mirror_open();
        let hidden = std::array::from_fn(|d| weigh_faces(f, d));
        let (walls, pushes) = region.map_or_else(Default::default, |region| {
            let covered: Vec<&Patch> = finer.iter().map(|f| &f.patch).collect();
            collect_walls(f, &region, &covered)
        });
        Ok(Self {
            walls,
            pushes,
            hidden,
        })
    }

    /// Speeds just inside of the body, as the mean of those next to them.
    /// Then the same rule moves the fluid next to walls and elsewhere.
    pub fn extend(&self, f: &mut Fields) {
        for (u, hidden) in f.u.iter_mut().zip(&self.hidden) {
            for (q, near) in hidden {
                u[*q] = near.iter().map(|&q| u[q]).sum::<f64>() / near.len() as f64;
            }
        }
    }

    /// Friction of each wall at the present speeds.
    /// `fluid` gives the kinematic viscosity in a cell, and its density in
    /// parts of that of the settings.
    pub fn friction(&self, f: &Fields, fluid: impl Fn(usize) -> [f64; 2] + Sync) -> Friction {
        let each = map_costly(self.walls.len().div_ceil(BATCH), |part| {
            let end = self.walls.len().min(BATCH * (part + 1));
            let walls = self.walls[BATCH * part..end].iter();
            let force = |w: &Wall| {
                let [nu, density] = fluid(w.cell);
                w.friction(f, nu).map(|v| v * density)
            };
            walls.map(force).collect::<Vec<_>>()
        });
        Friction(each.concat())
    }

    /// Let the friction act for a time.
    pub fn slow(&self, f: &mut Fields, friction: &Friction, dt: f64) {
        let scale = dt / f.patch.h.powi(3);
        for (w, force) in self.walls.iter().zip(&friction.0) {
            for (d, force) in force.iter().enumerate() {
                for (q, part) in w.takes[d] {
                    if f.give[d][q] > 0. {
                        f.u[d][q] += force * part * scale * f.light[d][q];
                    }
                }
            }
        }
    }

    /// `pressure` gives the pressure of a cell over the density.
    pub fn add_loads(
        &self,
        f: &Fields,
        friction: &Friction,
        density: f64,
        pressure: impl Fn(usize) -> f64,
        out: &mut [FlowLoad],
    ) {
        self.add_pushes(f, density, pressure, out);
        self.add_drag(friction, density, out);
    }

    pub fn add_pushes(
        &self,
        f: &Fields,
        density: f64,
        pressure: impl Fn(usize) -> f64,
        out: &mut [FlowLoad],
    ) {
        let side = f.patch.h * f.patch.h * density;
        for push in &self.pushes {
            let force = push.part.map(|v| v * pressure(push.cell) * side);
            let load = &mut out[push.body];
            add(
                force,
                push.center,
                &mut load.pressure_n,
                &mut load.pressure_nm,
            );
        }
    }

    pub fn add_drag(&self, friction: &Friction, density: f64, out: &mut [FlowLoad]) {
        for (w, friction) in self.walls.iter().zip(&friction.0) {
            let force = friction.map(|v| -v * density);
            let load = &mut out[w.body];
            add(force, w.center, &mut load.friction_n, &mut load.friction_nm);
        }
    }
}

/// Add a force at a place to a sum and to a moment about the origin.
fn add(force: [f64; 3], at: [f64; 3], sum: &mut [f64; 3], moment: &mut [f64; 3]) {
    for (d, (sum, moment)) in sum.iter_mut().zip(moment).enumerate() {
        let (a, b) = ((d + 1) % 3, (d + 2) % 3);
        *sum += force[d];
        *moment += at[a] * force[b] - at[b] * force[a];
    }
}

/// Mass that moves with a face in parts of a cell, or nothing if the face is
/// closed.
pub(super) fn mass_of(all: &[Vec<f64>; 3], s: Shape, d: usize, q: usize) -> Option<f64> {
    let open = all[d][q];
    if open == 0. {
        return None;
    }
    let mut near = s.stride.iter().flat_map(|t| [q - t, q + t]);
    if open == 1. && near.all(|q| all[d][q] == 1.) {
        return Some(1.);
    }
    // Openings around the fluid that moves with the face. Without this share
    // a face with a thin opening would change too fast.
    let mut around = 0.;
    let back = q - s.stride[d];
    for (e, (o, t)) in all.iter().zip(s.stride).enumerate() {
        around += if e == d {
            0.5 * (o[q - t] + o[q + t]) + open
        } else {
            0.5 * (o[q] + o[back] + o[q + t] + o[back + t])
        };
    }
    Some(open.max(around / 6.).min(1.))
}

/// A covered face with the open ones around it, if there are any.
pub(super) fn hide(
    all: &[Vec<f64>; 3],
    s: Shape,
    d: usize,
    q: usize,
) -> Option<(usize, Vec<usize>)> {
    let open = &all[d];
    if open[q] > 0. {
        return None;
    }
    let near = s.stride.iter().flat_map(|t| [q - t, q + t]);
    let near: Vec<usize> = near.filter(|&q| open[q] > 0.).collect();
    (!near.is_empty()).then_some((q, near))
}

/// Mass that moves with each face next to the body. Returns covered faces
/// with the open ones around them.
fn weigh_faces(f: &mut Fields, d: usize) -> Vec<(usize, Vec<usize>)> {
    let s = f.patch.shape;
    let mut hidden = Vec::new();
    faces(s, d, INSIDE, |c| {
        let q = s.at(c);
        hidden.extend(hide(&f.open, s, d, q));
        let light = mass_of(&f.open, s, d, q).map_or(0., |m| 1. / m);
        f.light[d][q] = light;
        if f.give[d][q] > 0. {
            f.give[d][q] = f.open[d][q] * light;
        }
    });
    hidden
}

fn collect_walls(f: &Fields, region: &Region, covered: &[&Patch]) -> (Vec<Wall>, Vec<Push>) {
    #[derive(Default)]
    struct Sum {
        vector: [f64; 3],
        moment: [f64; 3],
        size: f64,
    }
    impl Sum {
        fn add(&mut self, w: &CutCellWall) {
            let size = length(w.area_vector_m2);
            for d in 0..3 {
                self.vector[d] += w.area_vector_m2[d];
                self.moment[d] += size * w.centroid_m[d];
            }
            self.size += size;
        }
    }
    let (p, s, n) = (&f.patch, f.patch.shape, f.patch.shape.n);
    let (cut, sides) = (&region.cut, region.sides.as_ref());
    // Cells outside of the box or under a finer one belong to those.
    let own = |c: [isize; 3]| p.own(covered, c);
    // By cell, and by whether the cell keeps this side.
    let mut sums: BTreeMap<(usize, bool), Sum> = BTreeMap::new();
    let mut bodies = BTreeMap::new();
    let divided = |cell: usize| sides.is_some_and(|s| s.cells.contains(&cell));
    for (id, w) in cut.walls().iter().enumerate() {
        bodies.insert(w.cell, region.ids[cut.wall_body(id).unwrap_or(0)]);
        if !divided(w.cell) {
            sums.entry((w.cell, true)).or_default().add(w);
        }
    }
    for (kept, w) in sides.iter().flat_map(|s| &s.walls) {
        sums.entry((w.cell, *kept)).or_default().add(w);
    }
    let mut walls = Vec::new();
    for ((cell, kept), sum) in sums {
        let size = length(sum.vector);
        if size <= 1e-6 * sum.size {
            continue;
        }
        let mut c = region.cell(cell);
        if !own(c) {
            continue;
        }
        let normal = sum.vector.map(|v| v / size);
        let center = sum.moment.map(|v| v / sum.size);
        if !kept {
            // The fluid next to this wall is in the cell on that side.
            let steep = |a: usize, b: usize| {
                if normal[b].abs() > normal[a].abs() {
                    b
                } else {
                    a
                }
            };
            let d = steep(steep(0, 1), 2);
            let step = if normal[d] > 0. { 1 } else { -1 };
            c[d] = (c[d] + step).clamp(0, n[d] as isize - 1);
        }
        let body = bodies.get(&cell).copied().unwrap_or(0);
        walls.push(f.wall(body, c, sum.size, normal, center, [0.; 3], covered));
    }
    // Cells with closed sides are those with walls and their neighbors.
    let mut pushes: BTreeMap<usize, Push> = BTreeMap::new();
    for (&cell, &body) in &bodies {
        let c = region.cell(cell);
        let near = (0..3).flat_map(|d| {
            [-1, 1].map(|step| {
                let mut c = c;
                c[d] += step;
                c
            })
        });
        for c in std::iter::once(c).chain(near).filter(|&c| own(c)) {
            let q = s.at(c);
            let part: [f64; 3] = std::array::from_fn(|d| f.open[d][q] - f.open[d][q + s.stride[d]]);
            if part != [0.; 3] {
                pushes.entry(q).or_insert_with(|| Push {
                    body,
                    cell: q,
                    center: std::array::from_fn(|d| p.origin[d] + (c[d] as f64 + 0.5) * p.h),
                    part,
                });
            }
        }
    }
    (walls, pushes.into_values().collect())
}

/// Open faces around a point in cells of the box, with weights that add up
/// to one.
fn stencil(f: &Fields, d: usize, x: [f64; 3]) -> Vec<(usize, f64)> {
    let s = f.patch.shape;
    // Beyond walls of the tank the values mirror the body. Two layers of the
    // parent's fluid surround the other ends.
    let y: [f64; 3] = std::array::from_fn(|e| {
        let y = if e == d { x[e] } else { x[e] - 0.5 };
        y.clamp(-1., s.n[e] as f64 + if e == d { 1. } else { 0. })
    });
    let base = y.map(f64::floor);
    let mut all = Vec::new();
    for t in 0..8 {
        let high = [t & 1, t >> 1 & 1, t >> 2];
        let weight = |e: usize| {
            let part = y[e] - base[e];
            if high[e] == 1 { part } else { 1. - part }
        };
        let w: f64 = (0..3).map(weight).product();
        let q = s.at(std::array::from_fn(|e| base[e] as isize + high[e]));
        if w > 0. && f.open[d][q] > 0. {
            all.push((q, w));
        }
    }
    let sum: f64 = all.iter().map(|(_, w)| w).sum();
    for (_, w) in &mut all {
        *w /= sum;
    }
    all
}

impl Patch {
    /// Whether a cell lies in the box and outside of the `covered` parts.
    pub fn own(&self, covered: &[&Patch], c: [isize; 3]) -> bool {
        let under =
            |p: &&Patch| (0..3).all(|d| (p.low[d] as isize..p.high[d] as isize).contains(&c[d]));
        !covered.iter().any(under) && (0..3).all(|d| (0..self.shape.n[d] as isize).contains(&c[d]))
    }
}

impl Fields {
    /// Wall with the fluid of cell `c` next to it. It moves at `speed`.
    #[expect(clippy::too_many_arguments)]
    pub fn wall(
        &self,
        body: usize,
        c: [isize; 3],
        area: f64,
        normal: [f64; 3],
        center: [f64; 3],
        speed: [f64; 3],
        covered: &[&Patch],
    ) -> Wall {
        let (p, s) = (&self.patch, self.patch.shape);
        let q = s.at(c);
        let points = [REACH, 2. * REACH].map(|reach| {
            let at = |d: usize| (center[d] - p.origin[d]) / p.h + reach * normal[d];
            let x: [f64; 3] = std::array::from_fn(at);
            std::array::from_fn(|d| stencil(self, d, x))
        });
        let moves = [REACH, 2. * REACH].map(|reach| {
            let [y, z] = [1, 2].map(|e| {
                let first = p.origin[e] + p.h * (0.5 - PAD as f64);
                self.arm[e - 1] + center[e] + reach * p.h * normal[e] - first
            });
            [speed[0], speed[1] - self.turn * z, speed[2] + self.turn * y]
        });
        Wall {
            moves,
            cell: q,
            body,
            area,
            normal,
            center,
            reach: REACH * p.h,
            points,
            takes: std::array::from_fn(|d| {
                let pair = [0, 1].map(|side| {
                    let mut next = c;
                    next[d] += 2 * side - 1;
                    let q = q + side as usize * s.stride[d];
                    // A finer box moves the faces that it touches.
                    let inside = (0..s.n[d] as isize).contains(&next[d]);
                    let inner = inside && !p.own(covered, next);
                    (q, if inner { 0. } else { self.open[d][q] })
                });
                let whole = pair[0].1 + pair[1].1;
                pair.map(|(q, a)| (q, if whole > 0. { a / whole } else { 0. }))
            }),
        }
    }
}

impl Wall {
    fn friction(&self, f: &Fields, nu: f64) -> [f64; 3] {
        let [near, far] = [0, 1].map(|k| {
            let points = &self.points[k];
            let speed = |d: usize| points[d].iter().map(|&(q, w)| w * f.u[d][q]).sum::<f64>();
            let u: [f64; 3] = std::array::from_fn(|d| speed(d) - self.moves[k][d]);
            let through = dot(u, self.normal);
            std::array::from_fn(|d| u[d] - through * self.normal[d])
        });
        let speed = length(near);
        if speed == 0. || nu == 0. {
            return [0.; 3];
        }
        let stress = wall_stress(speed, self.reach, nu);
        // Inside of the viscous layer a parabola through both points and the
        // wall gives the slope there.
        let units = self.reach * stress.sqrt() / nu;
        let smooth = (-(units / 10.).powi(2)).exp() * nu / self.reach;
        std::array::from_fn(|d| {
            let law = near[d] / speed * stress;
            -self.area * (law + smooth * (near[d] - 0.5 * far[d]))
        })
    }
}

/// Stress over density at a smooth wall for a speed at a distance, from
/// Spalding's law.
pub(super) fn wall_stress(speed: f64, distance: f64, nu: f64) -> f64 {
    let (k, b) = (0.41, 5.2);
    let product = speed * distance / nu;
    if product < 1e-6 {
        return speed * nu / distance;
    }
    // Newton's method for the speed in wall units. Its product with the
    // distance in wall units is known.
    let mut up = product.sqrt().min(product.max(1.).ln() / k + b);
    let small = f64::exp(-k * b);
    for _ in 0..40 {
        let x = k * up;
        let rest = x.exp() - 1. - x - 0.5 * x * x;
        let y = up + small * (rest - x * x * x / 6.);
        let slope = 1. + small * k * rest;
        let step = (up * y - product) / (y + up * slope);
        up -= step;
        if step.abs() < 1e-12 * up {
            break;
        }
    }
    (speed / up).powi(2)
}
