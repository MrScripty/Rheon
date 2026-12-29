//! Friction in the voxels that a wall cuts or touches.
//!
//! The speed on a partly open face is the mean over its opening. It belongs
//! to the centroid of the opening and rises linearly from the wall, relative
//! to the motion of the wall. Strains between two such speeds compare them at
//! the same distance along the wall. Each wall patch adds the friction of the
//! slope next to it. All rows are squares of strains, so friction can only
//! take energy from the flow, and the loads on the bodies follow from the
//! work of their motion.
//!
//! Thin slivers of fluid have little mass and strong friction. These rows are
//! therefore solved for the speeds at the end of the step.
use super::{
    Axis, CutCellGeometry, Error, Fragments, State, Walls, coordinate, patch_area,
    patches::WetWalls,
};
use crate::voxel_material::{carried_mass, ordered::update};

mod law;
mod opening;
mod solve;

type Point = [f64; 3];
/// Voxels or faces that one task handles.
const TASK: usize = 256;
/// Cosine between walls that count as one plane.
const FLAT: f64 = 0.999;
/// Share of the usual smallest distance that still applies to one plane.
const FLOOR: f64 = 1e-6;

/// Mean position of two openings along an axis.
fn mean(sites: [&Site; 2], d: usize) -> f64 {
    let open = sites[0].open + sites[1].open;
    if open == 0. {
        return 0.5;
    }
    (sites[0].open * sites[0].at[d] + sites[1].open * sites[1].at[d]) / open
}

fn dot(a: Point, b: Point) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Voxels whose strains belong here and not to the interior.
pub(in crate::voxel_material::viscosity) struct Marks {
    counts: [usize; 3],
    near: Vec<bool>,
}

impl Marks {
    /// Wet voxels with a wall in or on them.
    pub fn new(cut: &CutCellGeometry) -> Result<Self, Error> {
        let grid = cut.geometry();
        let full = grid.cell_volume();
        let mut near = Vec::new();
        near.try_reserve_exact(grid.cell_len())
            .map_err(|_| Error::AllocationFailed)?;
        near.resize(grid.cell_len(), false);
        let volumes = cut.fluid_volumes();
        update(&mut near, &mut || false, |i, near| {
            let p = coordinate(grid, i);
            *near = volumes[i] > 0.
                && (volumes[i] != full
                    || Axis::ALL.into_iter().any(|axis| {
                        [0, 1].into_iter().any(|side| {
                            let mut q = p;
                            q[axis.index()] += side;
                            cut.open_areas(axis)[grid.face_unchecked(axis, q)] == 0.
                        })
                    }));
            Ok(())
        })?;
        // A wall can graze a voxel that keeps its full volume.
        for wall in cut.walls() {
            near[wall.cell] |= volumes[wall.cell] > 0.;
        }
        Ok(Self {
            counts: grid.counts(),
            near,
        })
    }

    pub fn cell(&self, [i, j, k]: [usize; 3]) -> bool {
        let [nx, ny, _] = self.counts;
        self.near[i + nx * (j + ny * k)]
    }

    /// The marks of all voxels in their order.
    pub fn cells(&self) -> &[bool] {
        &self.near
    }
}

/// Where the speed of one face belongs.
#[derive(Clone, Copy, Default)]
struct Site {
    axis: usize,
    index: usize,
    /// Zero for a speed that is not free.
    mass: f64,
    /// Fraction of the face that is open.
    open: f64,
    /// Centroid of the opening in units of the spacing, from the lower end of
    /// the face.
    at: Point,
    /// The same in m in world coordinates.
    position: Point,
    /// Direction out of the wall and distance to it. No wall plane if zero.
    normal: Point,
    distance: f64,
    /// Whether the patches beside the face lie in about one plane.
    plane: bool,
    body: Option<usize>,
}

impl Site {
    /// Whether the face moves with a body.
    fn blocked(&self) -> bool {
        self.open == 0. && self.body.is_some()
    }
}

/// One speed in a strain: `coefficient` times the speed of a site, plus
/// `shift` times the speed of its wall at `position`. The speed of the site
/// can count relative to the wall.
#[derive(Clone, Copy, Default)]
struct Term {
    site: usize,
    coefficient: f64,
    relative: bool,
    shift: f64,
    position: Point,
    body: Option<usize>,
}

/// What a strain belongs to, for the reported loads.
#[derive(Clone, Copy, Default)]
enum Source {
    #[default]
    Fluid,
    /// A wall patch and the part of its mean inverse distance in this strain.
    Patch(usize, f64),
    /// An end of the tank as its axis and side.
    End(usize, usize),
}

/// The loss rate is `weight` times the square of the strain.
#[derive(Clone, Copy, Default)]
struct Strain {
    weight: f64,
    terms: [Term; 4],
    len: usize,
    source: Source,
}

impl Strain {
    fn push(&mut self, term: Term) {
        self.terms[self.len] = term;
        self.len += 1;
    }

    fn terms(&self) -> &[Term] {
        &self.terms[..self.len]
    }
}

struct Patch {
    wall: crate::CutCellWall,
    normal: Point,
    area: f64,
    body: usize,
    fraction: f64,
    /// Smallest plausible distance of a speed from the patch.
    floor: f64,
}

pub(super) struct Near<'a> {
    state: &'a State,
    cut: &'a CutCellGeometry,
    walls: Walls<'a>,
    marks: &'a Marks,
    /// Dynamic viscosity of each voxel with its unresolved eddies. Friction
    /// at walls is turbulent then.
    eddies: Option<&'a [f64]>,
    patches: Vec<Patch>,
    /// Range in `patches` of each marked voxel, in the order of the voxels.
    cells: Vec<(usize, std::ops::Range<usize>)>,
    sites: Vec<Site>,
    /// First site of each axis and its sorted faces.
    faces: [(usize, Vec<usize>); 3],
}

impl<'a> Near<'a> {
    pub fn new(
        state: &'a State,
        cut: &'a CutCellGeometry,
        walls: Walls<'a>,
        fragments: Option<&'a Fragments>,
        marks: &'a Marks,
        eddies: Option<&'a [f64]>,
    ) -> Result<Self, Error> {
        let mut this = Self {
            state,
            cut,
            walls,
            marks,
            eddies,
            patches: Vec::new(),
            cells: Vec::new(),
            sites: Vec::new(),
            faces: Default::default(),
        };
        this.find_patches(fragments)?;
        this.find_sites()?;
        Ok(this)
    }

    fn find_patches(&mut self, fragments: Option<&Fragments>) -> Result<(), Error> {
        let wet = WetWalls::new(self.state, self.cut, fragments)?;
        let h = self.state.geometry().spacing();
        // The fluid of one side of a divided voxel only touches its patches.
        let mut areas = Vec::new();
        for i in 0..wet.len() {
            let Some(wet) = wet.get(i)? else { continue };
            let area = patch_area(&wet.patch)?;
            let normal = wet.patch.area_vector_m2.map(|a| a / area);
            areas.push(((wet.patch.cell, wet.part), wet.volume, area));
            self.patches.push(Patch {
                normal,
                area,
                body: wet.body.ok_or(Error::InvalidSolidMotion)?,
                fraction: wet.fraction,
                wall: wet.patch,
                floor: 0.25 * (0..3).map(|d| normal[d].abs() * h[d]).sum::<f64>(),
            });
        }
        let mut order = (0..self.patches.len()).collect::<Vec<_>>();
        order.sort_by_key(|&i| areas[i].0);
        for same in order.chunk_by(|&a, &b| areas[a].0 == areas[b].0) {
            let total = same.iter().map(|&i| areas[i].2).sum::<f64>();
            for &i in same {
                let floor = &mut self.patches[i].floor;
                *floor = floor.min(0.5 * areas[i].1 / total);
            }
        }
        // Stable, so the patches of a voxel keep their order.
        self.patches.sort_by_key(|p| p.wall.cell);
        let mut first = 0;
        for (cell, _) in self
            .marks
            .near
            .iter()
            .enumerate()
            .filter(|(_, near)| **near)
        {
            let len = self.patches[first..]
                .iter()
                .take_while(|p| p.wall.cell == cell)
                .count();
            self.cells.push((cell, first..first + len));
            first += len;
        }
        if first != self.patches.len() {
            return Err(Error::GeometryMismatch);
        }
        Ok(())
    }

    /// Edges between the faces of a marked voxel that no earlier marked voxel
    /// has, as the axis along them and the voxel above them.
    fn edges(&self, cell: usize, mut visit: impl FnMut(usize, [usize; 3])) {
        let n = self.state.geometry().counts();
        let periodic = self.state.periodic;
        let p = coordinate(self.state.geometry(), cell);
        for along in 0..3 {
            let (a, b) = ((along + 1) % 3, (along + 2) % 3);
            for corner in 0..4 {
                let mut q = p;
                q[a] = periodic.canonical_face(a, p[a] + (corner & 1), n[a]);
                q[b] = periodic.canonical_face(b, p[b] + (corner >> 1), n[b]);
                if periodic.active_face(a, q[a], n[a])
                    && periodic.active_face(b, q[b], n[b])
                    && self
                        .around(a, b, q)
                        .into_iter()
                        .find(|&r| self.marks.cell(r))
                        == Some(p)
                {
                    visit(along, q);
                }
            }
        }
    }

    /// The four voxels around an edge.
    fn around(&self, a: usize, b: usize, p: [usize; 3]) -> [[usize; 3]; 4] {
        let q = self.below(a, p);
        [p, q, self.below(b, p), self.below(b, q)]
    }

    /// Lower and upper face of a voxel.
    fn sides(&self, d: usize, p: [usize; 3]) -> [[usize; 3]; 2] {
        let mut high = p;
        high[d] =
            self.state
                .periodic
                .canonical_face(d, p[d] + 1, self.state.geometry().counts()[d]);
        [p, high]
    }

    fn below(&self, d: usize, mut p: [usize; 3]) -> [usize; 3] {
        let n = self.state.geometry().counts()[d];
        p[d] = self.state.periodic.previous(d, p[d], n);
        p
    }

    fn find_sites(&mut self) -> Result<(), Error> {
        let grid = self.state.geometry();
        let this = &*self;
        let parts = crate::parallel::map_costly(this.cells.len().div_ceil(TASK), |k| {
            let mut faces: [Vec<usize>; 3] = Default::default();
            let mut add = |d: usize, p| faces[d].push(grid.face_unchecked(Axis::ALL[d], p));
            for (cell, _) in this.cells.iter().skip(k * TASK).take(TASK) {
                let p = coordinate(grid, *cell);
                for d in 0..3 {
                    for q in this.sides(d, p) {
                        add(d, q);
                    }
                }
                this.edges(*cell, |along, p| {
                    let (a, b) = ((along + 1) % 3, (along + 2) % 3);
                    for (d, across) in [(a, b), (b, a)] {
                        add(d, p);
                        add(d, this.below(across, p));
                    }
                });
            }
            for faces in &mut faces {
                faces.sort_unstable();
                faces.dedup();
            }
            faces
        });
        let mut count = 0;
        for d in 0..3 {
            let mut all = Vec::new();
            all.try_reserve_exact(parts.iter().map(|faces| faces[d].len()).sum())
                .map_err(|_| Error::AllocationFailed)?;
            for faces in &parts {
                all.extend_from_slice(&faces[d]);
            }
            all.sort_unstable();
            all.dedup();
            let first = count;
            count += all.len();
            self.faces[d] = (first, all);
        }
        // The solver keeps the sites of each strain in 32 bits.
        if count >= u32::MAX as usize {
            return Err(Error::CapacityOverflow);
        }
        let this = &*self;
        let parts = crate::parallel::map_costly(count.div_ceil(TASK), |k| {
            (k * TASK..count.min((k + 1) * TASK))
                .map(|i| {
                    let d = usize::from(i >= this.faces[1].0) + usize::from(i >= this.faces[2].0);
                    let (first, faces) = &this.faces[d];
                    let face = faces[i - first];
                    let [nx, ny, _] = grid.face_counts(Axis::ALL[d]);
                    this.site(d, [face % nx, face / nx % ny, face / (nx * ny)])
                })
                .collect::<Result<Vec<_>, _>>()
        });
        let mut sites = Vec::new();
        sites
            .try_reserve_exact(count)
            .map_err(|_| Error::AllocationFailed)?;
        for part in parts {
            sites.extend(part?);
        }
        self.sites = sites;
        Ok(())
    }

    fn patches_of(&self, cell: usize) -> &[Patch] {
        self.cells
            .binary_search_by_key(&cell, |c| c.0)
            .map_or(&[], |i| &self.patches[self.cells[i].1.clone()])
    }

    fn site(&self, d: usize, p: [usize; 3]) -> Result<Site, Error> {
        let (state, cut) = (self.state, self.cut);
        let grid = state.geometry();
        let (axis, h) = (Axis::ALL[d], grid.spacing());
        let index = grid.face_unchecked(axis, p);
        let full = grid.cell_volume() / h[d];
        let open = (cut.open_areas(axis)[index] / full).min(1.);
        let mut site = Site {
            axis: d,
            index,
            mass: carried_mass(state, axis, p)?,
            open,
            at: [0.5; 3],
            ..Site::default()
        };
        site.at[d] = 0.;
        let corner: Point = std::array::from_fn(|j| grid.origin()[j] + h[j] * p[j] as f64);
        let n = grid.counts()[d];
        if open == 0. {
            site.position = std::array::from_fn(|j| corner[j] + h[j] * site.at[j]);
            site.body = cut.face_body(axis, index);
            return Ok(site);
        }
        // Mean plane of the patches in both voxels, relative to the face.
        let mut sum = [0.; 3];
        let mut center = [0.; 3];
        let mut area = 0.;
        let mut largest = 0.;
        let mut floor = f64::INFINITY;
        for upper in [false, true] {
            let mut q = p;
            if !upper {
                if p[d] == 0 && !state.periodic.0[d] {
                    continue;
                }
                q = self.below(d, p);
            } else if p[d] == n {
                continue;
            }
            for patch in self.patches_of(grid.cell_unchecked(q)) {
                let low: Point = std::array::from_fn(|j| {
                    let cell = grid.origin()[j] + h[j] * q[j] as f64;
                    let step = if j == d && !upper { h[j] } else { 0. };
                    patch.wall.centroid_m[j] - cell - step
                });
                for j in 0..3 {
                    sum[j] += patch.wall.area_vector_m2[j];
                    center[j] += patch.area * low[j];
                }
                area += patch.area;
                floor = f64::min(floor, patch.floor);
                if patch.area > largest {
                    largest = patch.area;
                    site.body = Some(patch.body);
                }
            }
        }
        let length = sum[0].hypot(sum[1]).hypot(sum[2]);
        // Opposite sides of a thin part have no common plane.
        if length > 0.5 * area && area > 0. {
            let normal = sum.map(|v| v / length);
            let (a, b) = ((d + 1) % 3, (d + 2) % 3);
            let [x, y] = opening::centroid([normal[a] * h[a], normal[b] * h[b]], open);
            (site.at[a], site.at[b]) = (x, y);
            let offset = std::array::from_fn(|j| site.at[j] * h[j] - center[j] / area);
            site.normal = normal;
            // One plane is enough to know the opening, however small it is.
            site.plane = length > FLAT * area;
            let floor = if site.plane { FLOOR * floor } else { floor };
            site.distance = dot(normal, offset).max(floor);
        }
        site.position = std::array::from_fn(|j| corner[j] + h[j] * site.at[j]);
        Ok(site)
    }

    /// Site of a face next to a marked voxel or edge.
    fn at(&self, d: usize, p: [usize; 3]) -> usize {
        let (first, faces) = &self.faces[d];
        let face = self.state.geometry().face_unchecked(Axis::ALL[d], p);
        first + faces.partition_point(|&f| f < face)
    }

    /// Strains in one marked voxel and at the edges that belong to it.
    fn strains(&self, i: usize, out: &mut Vec<Strain>) -> Result<(), Error> {
        let (cell, patches) = &self.cells[i];
        self.normal_strains(*cell, out);
        for patch in patches.clone() {
            self.patch_strains(patch, out)?;
        }
        self.end_strains(*cell, out)?;
        self.edges(*cell, |along, p| out.extend(self.shear_strain(along, p)));
        Ok(())
    }

    fn viscosity(&self, cell: usize) -> f64 {
        self.eddies
            .map_or_else(|| self.molecular(cell), |eddies| eddies[cell])
    }

    fn molecular(&self, cell: usize) -> f64 {
        let state = self.state;
        state.materials.viscosity(state.liquid_fraction()[cell])
    }

    /// The speed of a site moved by `shifts` in the plane of its face.
    fn moved(&self, site: usize, shifts: Point, sign: f64) -> Term {
        let s = &self.sites[site];
        let mut term = Term {
            site,
            coefficient: sign,
            position: std::array::from_fn(|j| s.position[j] + shifts[j]),
            body: s.body,
            ..Term::default()
        };
        if s.blocked() {
            // The whole face moves with the wall.
            term.coefficient = 0.;
            term.shift = sign;
        } else if s.body.is_some() {
            if s.distance > 0. {
                // The planes of two facets can meet inside of a voxel.
                term.coefficient *= (1. + dot(s.normal, shifts) / s.distance).clamp(0., 3.);
            }
            term.relative = true;
            term.shift = sign;
        }
        term
    }

    /// Position at which to compare two speeds. A speed without a wall beside
    /// it is only known in the middle of its face.
    fn line(&self, pair: [usize; 2], between: Point) -> Point {
        let free = |s: &&Site| s.body.is_none();
        let site = pair.iter().map(|&i| &self.sites[i]).find(free);
        site.map_or(between, |s| s.at)
    }

    fn normal_strains(&self, cell: usize, out: &mut Vec<Strain>) {
        let grid = self.state.geometry();
        let h = grid.spacing();
        let weight = 2. * self.viscosity(cell) * self.cut.fluid_volumes()[cell];
        if weight == 0. {
            return;
        }
        let p = coordinate(grid, cell);
        for d in 0..3 {
            let pair = self.sides(d, p).map(|q| self.at(d, q));
            let [low, high] = pair.map(|i| &self.sites[i]);
            // Compare both speeds on the same line across the voxel.
            let line = self.line(pair, std::array::from_fn(|j| mean([low, high], j)));
            let mut strain = Strain {
                weight,
                ..Strain::default()
            };
            for (i, sign) in pair.into_iter().zip([-1., 1.]) {
                let shifts = std::array::from_fn(|j| {
                    if j == d {
                        return 0.;
                    }
                    (line[j] - self.sites[i].at[j]) * h[j]
                });
                strain.push(self.moved(i, shifts, sign / h[d]));
            }
            out.push(strain);
        }
    }

    fn shear_strain(&self, along: usize, p: [usize; 3]) -> Option<Strain> {
        let grid = self.state.geometry();
        let h = grid.spacing();
        let (a, b) = ((along + 1) % 3, (along + 2) % 3);
        // Harmonic mean of the viscosity around the edge.
        let mut inverse = 0.;
        let mut wet = 0.;
        for q in self.around(a, b, p) {
            let cell = grid.cell_unchecked(q);
            if self.cut.fluid_volumes()[cell] > 0. {
                let mu = self.viscosity(cell);
                if mu == 0. {
                    return None;
                }
                inverse += 1. / mu;
                wet += 1.;
            }
        }
        let pairs = [(a, b), (b, a)].map(|(d, across)| {
            let pair = [self.at(d, self.below(across, p)), self.at(d, p)];
            (across, pair)
        });
        let mut strain = Strain::default();
        let mut volume = 0.;
        let mut count = 0.;
        for (k, &(across, pair)) in pairs.iter().enumerate() {
            let [s, t] = pair.map(|i| &self.sites[i]);
            if s.open == 0. || t.open == 0. {
                // The closed face lies in the wall and its patch adds the
                // friction. Only the turning of the wall remains here.
                let closed = pair[usize::from(s.open != 0.)];
                if self.sites[closed].blocked() {
                    for sign in [-1., 1.] {
                        let mut position = self.sites[closed].position;
                        position[across] += sign * h[across];
                        strain.push(Term {
                            site: closed,
                            shift: sign / (2. * h[across]),
                            position,
                            body: self.sites[closed].body,
                            ..Term::default()
                        });
                    }
                }
                continue;
            }
            // The other two faces lie between these speeds.
            let [low, high] = pairs[1 - k].1.map(|i| &self.sites[i]);
            let open = low.open + high.open;
            let line = self.line(pair, std::array::from_fn(|j| mean([low, high], j)))[along];
            // Two slivers beside the edge can almost touch.
            let distance = 1. + t.at[across] - s.at[across];
            let length = distance.max(0.25);
            for (i, sign) in pair.into_iter().zip([-1., 1.]) {
                let mut shifts = [0.; 3];
                shifts[along] = (line - self.sites[i].at[along]) * h[along];
                shifts[across] = 0.5 * sign * (length - distance) * h[across];
                strain.push(self.moved(i, shifts, sign / (length * h[across])));
            }
            count += 1.;
            volume += 0.5 * open * length;
        }
        if volume == 0. {
            return None;
        }
        strain.weight = wet / inverse * grid.cell_volume() * volume / count;
        Some(strain)
    }

    /// How much more friction a turbulent layer has at a wall than a linear
    /// profile with the same speed beside it. `wall` gives the speed of the
    /// wall along an axis, and `kinematic` is the molecular viscosity.
    fn turbulence(
        &self,
        cell: usize,
        (normal, center): (Point, Point),
        floor: f64,
        kinematic: f64,
        wall: impl Fn(usize, Point) -> Result<f64, Error>,
    ) -> Result<f64, Error> {
        if self.eddies.is_none() {
            return Ok(1.);
        }
        let grid = self.state.geometry();
        let h = grid.spacing();
        let p = coordinate(grid, cell);
        // Mean speed relative to the wall and mean distance of the open faces.
        let mut speed = [0.; 3];
        let mut distance = 0.;
        for d in 0..3 {
            let pair = self.sides(d, p).map(|q| self.at(d, q));
            let total = pair.iter().map(|&i| self.sites[i].open).sum::<f64>();
            if total == 0. {
                continue;
            }
            let mut from = 0.;
            for (side, &i) in pair.iter().enumerate() {
                let s = &self.sites[i];
                if s.open > 0. {
                    let offset = std::array::from_fn(|j| {
                        let at = if j == d { side as f64 } else { s.at[j] };
                        at * h[j] - center[j]
                    });
                    let share = s.open / total;
                    speed[d] += share * (self.speed(i) - wall(d, s.position)?);
                    from += share * dot(normal, offset).max(floor);
                }
            }
            distance += 0.5 * (1. - normal[d] * normal[d]) * from;
        }
        let across = dot(speed, normal);
        let along: Point = std::array::from_fn(|d| speed[d] - across * normal[d]);
        let along = dot(along, along).sqrt();
        Ok(law::factor(along * distance / kinematic))
    }

    /// Friction of a layer beside a plane through `center`, measured from the
    /// lower corner of the voxel. The force along each axis is `resistance`
    /// times the slope of the velocity there. Both faces across the axis have
    /// a slope of their own, and count by their openings and more the closer
    /// they are to the wall. The force is then exact for a linear profile, and
    /// no pattern of speeds escapes it.
    fn layer(
        &self,
        cell: usize,
        (normal, center): (Point, Point),
        floor: f64,
        resistance: f64,
        mut add: impl FnMut(usize, f64, Strain),
    ) {
        let grid = self.state.geometry();
        let h = grid.spacing();
        let p = coordinate(grid, cell);
        for d in 0..3 {
            let pair = self.sides(d, p).map(|q| self.at(d, q));
            let total = pair.iter().map(|&i| self.sites[i].open).sum::<f64>();
            // Inverse distance and share of each face.
            let mut slopes = [(0., 0.); 2];
            for (side, (slope, &i)) in slopes.iter_mut().zip(&pair).enumerate() {
                let s = &self.sites[i];
                if s.open > 0. {
                    // Relative to this voxel, also across a periodic end.
                    let offset = std::array::from_fn(|j| {
                        let at = if j == d { side as f64 } else { s.at[j] };
                        at * h[j] - center[j]
                    });
                    let same = s.plane && dot(normal, s.normal) > FLAT;
                    let floor = if same { FLOOR * floor } else { floor };
                    *slope = (1. / dot(normal, offset).max(floor), s.open / total);
                }
            }
            let sum = slopes
                .iter()
                .map(|(inverse, share)| inverse * share)
                .sum::<f64>();
            for (site, (inverse, share)) in pair.into_iter().zip(slopes) {
                if share > 0. {
                    let mut strain = Strain {
                        weight: resistance * share / sum,
                        ..Strain::default()
                    };
                    strain.push(Term {
                        site,
                        coefficient: inverse,
                        ..Term::default()
                    });
                    add(d, inverse * share, strain);
                }
            }
        }
    }

    /// Friction of one wall patch. The component across the wall has no slope
    /// there in an incompressible fluid, so resisting it as well costs no
    /// accuracy. It keeps thin slivers from moving freely across the wall.
    fn patch_strains(&self, patch: usize, out: &mut Vec<Strain>) -> Result<(), Error> {
        let grid = self.state.geometry();
        let data = &self.patches[patch];
        let mu = self.state.materials.viscosity(data.fraction);
        if mu == 0. {
            return Ok(());
        }
        let p = coordinate(grid, data.wall.cell);
        let center = std::array::from_fn(|j| {
            data.wall.centroid_m[j] - (grid.origin()[j] + grid.spacing()[j] * p[j] as f64)
        });
        let rho = self.state.materials.density(data.fraction);
        let plane = (data.normal, center);
        let more = self.turbulence(data.wall.cell, plane, data.floor, mu / rho, |d, at| {
            self.wall_speed(Some(data.body), d, at)
        })?;
        self.layer(
            data.wall.cell,
            plane,
            data.floor,
            mu * data.area,
            |d, inverse, mut strain| {
                let along = 0.5 * (1. - data.normal[d] * data.normal[d]);
                strain.source = Source::Patch(patch, along * inverse);
                // Only friction along the wall is turbulent.
                strain.weight *= 1. + 2. * along * (more - 1.);
                strain.terms[0].relative = true;
                strain.terms[0].body = Some(data.body);
                out.push(strain);
            },
        );
        Ok(())
    }

    /// Friction on the ends of the tank that hold the fluid.
    fn end_strains(&self, cell: usize, out: &mut Vec<Strain>) -> Result<(), Error> {
        let grid = self.state.geometry();
        let (n, h) = (grid.counts(), grid.spacing());
        let p = coordinate(grid, cell);
        let mu = self.molecular(cell);
        for d in 0..3 {
            for (side, no_slip) in self.state.no_slip_walls.0[d].into_iter().enumerate() {
                if !no_slip || p[d] != side * (n[d] - 1) || mu == 0. {
                    continue;
                }
                let area =
                    self.sites[self.at(d, self.sides(d, p)[side])].open * grid.cell_volume() / h[d];
                let mut normal = [0.; 3];
                let mut center = [0.; 3];
                normal[d] = 1. - 2. * side as f64;
                center[d] = side as f64 * h[d];
                let floor = 1e-6 * h[d];
                let rho = self
                    .state
                    .materials
                    .density(self.state.liquid_fraction()[cell]);
                let still = |_: usize, _: Point| Ok(0.);
                let more = self.turbulence(cell, (normal, center), floor, mu / rho, still)?;
                self.layer(
                    cell,
                    (normal, center),
                    floor,
                    mu * area,
                    |a, _, mut strain| {
                        if a != d && area > 0. {
                            strain.source = Source::End(d, side);
                            strain.weight *= more;
                            out.push(strain);
                        }
                    },
                );
            }
        }
        Ok(())
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::voxel_material::RigidWallVelocity;

    /// Axis, index and centroid of the faces with a wall in one of their
    /// voxels.
    pub fn openings(state: &State) -> Vec<(usize, usize, Point)> {
        let cut = state.cut_cell_geometry().unwrap();
        let marks = Marks::new(cut).unwrap();
        let walls = vec![RigidWallVelocity::STATIONARY; cut.body_count()];
        let mut near = Near {
            state,
            cut,
            walls: Walls(&walls),
            marks: &marks,
            eddies: None,
            patches: Vec::new(),
            cells: Vec::new(),
            sites: Vec::new(),
            faces: Default::default(),
        };
        let fragments = super::super::tests::parts(state);
        near.find_patches(fragments.as_ref()).unwrap();
        near.find_sites().unwrap();
        let open = near.sites.iter().filter(|s| s.open > 0. && s.mass > 0.);
        open.map(|s| (s.axis, s.index, s.position)).collect()
    }

    /// For each planar cut voxel set the speeds to a linear profile over its
    /// wall and compare the force on the patch. Returns the number of them.
    pub fn check_linear_profile(
        state: &State,
        moved: &mut State,
        marks: &Marks,
        wall: RigidWallVelocity,
    ) -> usize {
        let cut = state.cut_cell_geometry().unwrap();
        let walls = [wall];
        let parts = super::super::tests::parts(state);
        let near = Near::new(state, cut, Walls(&walls), parts.as_ref(), marks, None).unwrap();
        let same = |a: &Patch, b: &Patch| {
            dot(a.normal, b.normal) > 1. - 1e-9
                && (0..3)
                    .map(|j| a.normal[j] * (a.wall.centroid_m[j] - b.wall.centroid_m[j]))
                    .sum::<f64>()
                    .abs()
                    < 1e-9
        };
        let mut count = 0;
        for (cell, patches) in &near.cells {
            let Some(first) = near.patches[patches.clone()].first() else {
                continue;
            };
            // Only one plane may cut the voxels on both sides of its faces.
            let p = coordinate(state.geometry(), *cell);
            let single = (0..3).all(|d| {
                [p[d].wrapping_sub(1), p[d], p[d] + 1].iter().all(|&i| {
                    let mut q = p;
                    q[d] = i;
                    i >= 10
                        || near
                            .patches_of(state.geometry().cell_unchecked(q))
                            .iter()
                            .all(|b| same(first, b))
                })
            });
            if !single {
                continue;
            }
            count += 1;
            let n = first.normal;
            let slope = [0.7, -0.4, 1.1];
            let across = dot(slope, n);
            let slope: Point = std::array::from_fn(|d| slope[d] - across * n[d]);
            for site in near.sites.iter().filter(|s| s.open > 0.) {
                let offset = std::array::from_fn(|j| site.position[j] - first.wall.centroid_m[j]);
                moved.velocity[site.axis][site.index] =
                    wall.translation_m_s[site.axis] + slope[site.axis] * dot(n, offset);
            }
            let near = Near::new(moved, cut, Walls(&walls), parts.as_ref(), marks, None).unwrap();
            let mut force = [0.; 3];
            let mut strains = Vec::new();
            for i in patches.clone() {
                near.patch_strains(i, &mut strains).unwrap();
            }
            for strain in &strains {
                let stress = strain.weight * near.rate(strain, |_| 0.).unwrap()[0];
                for term in strain.terms() {
                    force[near.sites[term.site].axis] += stress * term.coefficient;
                }
            }
            let area = near.patches[patches.clone()]
                .iter()
                .map(|p| p.area)
                .sum::<f64>();
            let mu = near.viscosity(*cell);
            for d in 0..3 {
                let error = (force[d] - mu * area * slope[d]).abs();
                // Openings of a face with less than a full plane are exact
                // only up to the rounding of their area.
                assert!(error < 1e-6 * mu * area, "{cell} {d} {force:?} {slope:?}");
            }
        }
        count
    }
}
