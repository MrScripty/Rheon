//! Layers of voxels with different widths.
//!
//! The cut geometry only knows a lattice of equal voxels. It agrees with the
//! world in the core, where moving bodies stay. Everywhere else each voxel is
//! a box that the lattice shows with another width along each axis. Such a map
//! keeps every share of a volume or an area, also in voxels that a fixed body
//! cuts. The real sizes enter as factors on volumes, areas and distances. The
//! core has the narrowest layers, so no factor is below one.
use super::{VoxelMaterialError as Error, VoxelMaterialState as State};
use crate::{Axis, CollisionMesh, CutCellGeometry, CutCellWall, GridGeometry, MeshPolicy};
use std::{collections::HashMap, sync::Arc};

type Point = [f64; 3];
type Cell = [usize; 3];

/// Layers of the core that must stay free of solids beside wider voxels.
const CLEARANCE: f64 = 3.;
/// Neighbors differ by less than this, so all rules for equal voxels hold up.
const MAX_GROWTH: f64 = 1.5;
/// Longest edge of a voxel in the core over the shortest one.
const MAX_RATIO: f64 = 8. * (1. + 1e-9);

/// Vertices closer to a layer plane than this share of a layer move onto it.
const SNAP: f64 = 1e-6;

/// Factors on the sizes of the lattice.
#[derive(Debug, PartialEq)]
pub(crate) struct Stretch {
    /// Width of each layer.
    width: [Vec<f64>; 3],
    /// Distance between the voxel centres on both sides of a face. At an end
    /// it is the width of the last voxel.
    gap: [Vec<f64>; 3],
    /// Position of each layer of faces in m.
    planes: [Vec<f64>; 3],
    /// First and end layer of the core.
    core: [[usize; 2]; 3],
}

/// A core of equal voxels in a larger box. See [Self::new].
#[derive(Debug, Clone, PartialEq)]
pub struct StretchedGrid {
    lattice: GridGeometry,
    stretch: Arc<Stretch>,
}

/// Widths, outwards, of the fewest layers that fill `distance` and grow by a
/// constant ratio of at most `growth`. All in units of the core spacing.
fn layers(distance: f64, growth: f64) -> Result<Vec<f64>, Error> {
    if distance.abs() < 1e-9 {
        return Ok(Vec::new());
    }
    let filled = |ratio: f64, n: usize| (1..=n).map(|k| ratio.powi(k as i32)).sum::<f64>();
    let n = (1..=1000)
        .find(|&n| filled(growth, n) >= distance * (1. - 1e-12))
        .ok_or(Error::InvalidSettings)?;
    let [mut low, mut high] = [1. / growth, growth];
    if filled(low, n) > distance {
        // Too close for one layer.
        return Err(Error::InvalidSettings);
    }
    for _ in 0..100 {
        let ratio = 0.5 * (low + high);
        if filled(ratio, n) < distance {
            low = ratio;
        } else {
            high = ratio;
        }
    }
    let ratio = 0.5 * (low + high);
    let widths = (1..=n).map(|k| ratio.powi(k as i32)).collect::<Vec<_>>();
    let scale = distance / widths.iter().sum::<f64>();
    Ok(widths.into_iter().map(|w| w * scale).collect())
}

impl StretchedGrid {
    /// Fill the box `domain` with voxels. Those in the box `core` are cubes
    /// with edges of `spacing_m`. Outside of it each layer is wider than the
    /// one before by up to the factor `growth`, from above 1 to 1.5. Both
    /// boxes hold the low and high end of each axis in m. The core measures a
    /// whole number of voxels and may reach the ends of the domain.
    ///
    /// A ratio of 1.1 costs little accuracy. The flow outside of the core is
    /// resolved more coarsely, so keep wakes and surfaces of interest inside.
    pub fn new(
        spacing_m: f64,
        core: [[f64; 2]; 3],
        domain: [[f64; 2]; 3],
        growth: f64,
    ) -> Result<Self, Error> {
        Self::with_spacing([spacing_m; 3], core, domain, growth)
    }

    /// The same with a spacing for each axis, up to a ratio of 8. The flow along
    /// a wing or a blade changes slowly, so voxels can be longer in that
    /// direction.
    pub fn with_spacing(
        spacing_m: [f64; 3],
        core: [[f64; 2]; 3],
        domain: [[f64; 2]; 3],
        growth: f64,
    ) -> Result<Self, Error> {
        let largest = spacing_m.into_iter().fold(0., f64::max);
        let sound = spacing_m
            .iter()
            .all(|h| h.is_normal() && *h > 0. && largest <= MAX_RATIO * h)
            && growth > 1.
            && growth <= MAX_GROWTH;
        if !sound || core.iter().chain(&domain).flatten().any(|x| !x.is_finite()) {
            return Err(Error::InvalidSettings);
        }
        let mut width: [Vec<f64>; 3] = Default::default();
        let mut range = [[0; 2]; 3];
        let mut origin = [0.; 3];
        for d in 0..3 {
            let [low, high] = core[d];
            let spacing_m = spacing_m[d];
            let cells = ((high - low) / spacing_m).round();
            let whole = ((high - low) / spacing_m - cells).abs() < 1e-6;
            if !whole || !(1. ..=1e4).contains(&cells) {
                return Err(Error::InvalidSettings);
            }
            let below = (low - domain[d][0]) / spacing_m;
            let above = (domain[d][1] - high) / spacing_m;
            if below < -1e-6 || above < -1e-6 {
                return Err(Error::InvalidSettings);
            }
            let mut widths = layers(below, growth)?;
            widths.reverse();
            range[d][0] = widths.len();
            widths.resize(widths.len() + cells as usize, 1.);
            range[d][1] = widths.len();
            widths.extend(layers(above, growth)?);
            origin[d] = low - range[d][0] as f64 * spacing_m;
            width[d] = widths;
        }
        let counts = [0, 1, 2].map(|d| width[d].len() as u64);
        let lattice =
            GridGeometry::new(counts, spacing_m, origin).map_err(|_| Error::InvalidSettings)?;
        Ok(Self {
            stretch: Arc::new(Stretch::new(&lattice, width, range)),
            lattice,
        })
    }

    /// Layers between the given planes across X, Y and Z, in m and in rising
    /// order. Fixed bodies may lie anywhere, so the layers can be narrow at the
    /// nose and the tail of a wing or at the crest of a dam and wider between
    /// them. Neighbors may differ by up to a factor of 1.5.
    ///
    /// The core holds the narrowest layers. If an axis has several groups of
    /// them, it is the longest one. Moving bodies must stay in the core.
    pub fn from_planes(planes_m: [&[f64]; 3]) -> Result<Self, Error> {
        let mut width: [Vec<f64>; 3] = Default::default();
        let mut core = [[0; 2]; 3];
        let mut spacing = [0.; 3];
        let mut origin = [0.; 3];
        for d in 0..3 {
            let size = |w: &[f64]| w[1] - w[0];
            let sizes = planes_m[d].windows(2).map(size).collect::<Vec<_>>();
            let h = sizes.iter().copied().fold(f64::INFINITY, f64::min);
            let sound = planes_m[d].iter().all(|x| x.is_finite()) && h.is_normal() && h > 0.;
            if !sound {
                return Err(Error::InvalidSettings);
            }
            // Equal layers differ by the rounding of their planes.
            let widths = sizes
                .iter()
                .map(|w| if *w <= h * (1. + 1e-6) { 1. } else { w / h })
                .collect::<Vec<_>>();
            if widths.windows(2).any(|w| {
                let ratio = w[1] / w[0];
                !(1. / MAX_GROWTH - 1e-9..=MAX_GROWTH + 1e-9).contains(&ratio)
            }) {
                return Err(Error::InvalidSettings);
            }
            let mut first = 0;
            for same in widths.chunk_by(|a, b| a == b) {
                if same[0] == 1. && same.len() > core[d][1] - core[d][0] {
                    core[d] = [first, first + same.len()];
                }
                first += same.len();
            }
            let [first, end] = core[d];
            spacing[d] = (planes_m[d][end] - planes_m[d][first]) / (end - first) as f64;
            origin[d] = planes_m[d][first] - first as f64 * spacing[d];
            width[d] = widths;
        }
        let largest = spacing.into_iter().fold(0., f64::max);
        if spacing.iter().any(|h| largest > MAX_RATIO * h) {
            return Err(Error::InvalidSettings);
        }
        let counts = [0, 1, 2].map(|d| width[d].len() as u64);
        let lattice =
            GridGeometry::new(counts, spacing, origin).map_err(|_| Error::InvalidSettings)?;
        Ok(Self {
            stretch: Arc::new(Stretch::new(&lattice, width, core)),
            lattice,
        })
    }

    /// Voxels per axis.
    pub fn counts(&self) -> [usize; 3] {
        self.lattice.counts()
    }

    pub fn cell_len(&self) -> usize {
        self.lattice.cell_len()
    }

    /// Equal voxels with the same counts. They agree with this grid in the
    /// core only. The indices of voxels and faces are the same.
    pub fn lattice(&self) -> &GridGeometry {
        &self.lattice
    }

    /// Positions of the voxel boundaries along an axis in m.
    pub fn planes_m(&self, axis: Axis) -> &[f64] {
        &self.stretch.planes[axis.index()]
    }

    /// Centre of a voxel, or None outside of the grid.
    pub fn cell_center_m(&self, cell: [usize; 3]) -> Option<[f64; 3]> {
        self.lattice.cell_index(cell)?;
        Some([0, 1, 2].map(|d| self.stretch.middle(d, cell[d])))
    }

    /// Centre of a voxel face, or None outside of the grid.
    pub fn face_center_m(&self, axis: Axis, face: [usize; 3]) -> Option<[f64; 3]> {
        self.lattice.face_index(axis, face)?;
        Some([0, 1, 2].map(|d| {
            if d == axis.index() {
                self.stretch.planes[d][face[d]]
            } else {
                self.stretch.middle(d, face[d])
            }
        }))
    }

    /// Volume of a voxel, or None outside of the grid.
    pub fn cell_volume_m3(&self, cell: [usize; 3]) -> Option<f64> {
        self.lattice.cell_index(cell)?;
        Some(self.lattice.cell_volume() * self.stretch.size(cell))
    }

    pub(super) fn stretch(&self) -> Arc<Stretch> {
        self.stretch.clone()
    }
}

impl Stretch {
    /// `width` is 1 for all layers in the range `core`.
    pub fn new(lattice: &GridGeometry, width: [Vec<f64>; 3], core: [[usize; 2]; 3]) -> Self {
        let gap = width.each_ref().map(|w| {
            let n = w.len();
            let mut gap = vec![w[0]; n + 1];
            for i in 1..n {
                gap[i] = 0.5 * w[i - 1] + 0.5 * w[i];
            }
            gap[n] = w[n - 1];
            gap
        });
        let [x, y, z] = [0, 1, 2].map(|d| {
            let [first, end] = core[d];
            let h = lattice.spacing()[d];
            // The core agrees with the lattice in every bit.
            let mut plane = (0..=width[d].len())
                .map(|i| lattice.origin()[d] + i as f64 * h)
                .collect::<Vec<_>>();
            for i in (0..first).rev() {
                plane[i] = plane[i + 1] - width[d][i] * h;
            }
            for i in end..width[d].len() {
                plane[i + 1] = plane[i] + width[d][i] * h;
            }
            plane
        });
        Self {
            width,
            gap,
            planes: [x, y, z],
            core,
        }
    }

    fn middle(&self, d: usize, i: usize) -> f64 {
        0.5 * self.planes[d][i] + 0.5 * self.planes[d][i + 1]
    }

    /// Position of a layer of faces in m.
    pub fn plane(&self, d: usize, i: usize) -> f64 {
        self.planes[d][i]
    }

    /// Volume of a voxel.
    pub fn size(&self, p: Cell) -> f64 {
        self.width[0][p[0]] * self.width[1][p[1]] * self.width[2][p[2]]
    }

    pub fn width(&self, d: usize, i: usize) -> f64 {
        self.width[d][i]
    }

    pub fn gap(&self, d: usize, i: usize) -> f64 {
        self.gap[d][i]
    }

    pub fn widths(&self, d: usize) -> &[f64] {
        &self.width[d]
    }

    pub fn gaps(&self, d: usize) -> &[f64] {
        &self.gap[d]
    }

    /// Area of a face across `d`.
    pub fn area(&self, d: usize, p: Cell) -> f64 {
        let [a, b] = [(d + 1) % 3, (d + 2) % 3];
        self.width[a][p[a]] * self.width[b][p[b]]
    }

    /// Volume between the centres on both sides of a face.
    pub fn dual(&self, d: usize, p: Cell) -> f64 {
        self.gap[d][p[d]] * self.area(d, p)
    }

    /// [Self::area] of the faces of a row from `p` on.
    pub fn areas(&self, d: usize, p: Cell, out: &mut [f64]) {
        if d == 0 {
            return out.fill(self.area(d, p));
        }
        let side = self.width[3 - d][p[3 - d]];
        for (area, width) in out.iter_mut().zip(&self.width[0][p[0]..]) {
            *area = side * width;
        }
    }

    /// [Self::dual] of the faces of a row from `p` on.
    pub fn duals(&self, d: usize, p: Cell, out: &mut [f64]) {
        self.areas(d, p, out);
        if d == 0 {
            for (dual, gap) in out.iter_mut().zip(&self.gap[0][p[0]..]) {
                *dual *= gap;
            }
        } else {
            let gap = self.gap[d][p[d]];
            out.iter_mut().for_each(|dual| *dual *= gap);
        }
    }

    /// Number of core voxels with the same volume as the domain.
    pub fn total(&self) -> f64 {
        let sum = |d: usize| self.width[d].iter().sum::<f64>();
        sum(0) * sum(1) * sum(2)
    }

    /// Where the lattice shows a coordinate.
    fn shown(&self, grid: &GridGeometry, d: usize, x: f64) -> f64 {
        let planes = &self.planes[d];
        let n = self.width[d].len();
        let i = planes.partition_point(|p| *p <= x).clamp(1, n) - 1;
        let [first, end] = self.core[d];
        if (first..end).contains(&i) {
            return x;
        }
        let low = grid.origin()[d] + i as f64 * grid.spacing()[d];
        let high = grid.origin()[d] + (i + 1) as f64 * grid.spacing()[d];
        if x == planes[i + 1] {
            return high;
        }
        low + (x - planes[i]) / self.width[d][i]
    }

    /// Real coordinate of a point that the lattice shows in or on layer `i`.
    pub fn real(&self, grid: &GridGeometry, d: usize, i: usize, x: f64) -> f64 {
        let [first, end] = self.core[d];
        if (first..end).contains(&i) {
            return x;
        }
        let low = grid.origin()[d] + i as f64 * grid.spacing()[d];
        self.planes[d][i] + (x - low) * self.width[d][i]
    }

    /// Index of a coordinate among the planes of an axis or among the middles
    /// of its layers, with the share of the way to the next one.
    pub fn place(&self, d: usize, x: f64, middles: bool) -> f64 {
        let at = |i: usize| {
            if middles {
                self.middle(d, i)
            } else {
                self.planes[d][i]
            }
        };
        let last = self.width[d].len() - usize::from(middles);
        if last == 0 {
            return 0.;
        }
        // Beyond the ends the next distance goes on.
        let mut low = 0;
        let mut high = last;
        while high - low > 1 {
            let mid = low + (high - low) / 2;
            if at(mid) <= x {
                low = mid;
            } else {
                high = mid;
            }
        }
        low as f64 + (x - at(low)) / (at(high) - at(low))
    }

    /// The image of a surface in the lattice. A layer plane where the width
    /// changes bends it, so its triangles are divided there. Triangles with a
    /// common edge divide it at the same points, and a closed surface stays
    /// closed. None if the lattice shows the surface as it is.
    pub fn image(
        &self,
        grid: &GridGeometry,
        mesh: &CollisionMesh,
    ) -> Result<Option<CollisionMesh>, Error> {
        let (low, high): (Point, Point) = mesh.bounds();
        let inside = |d: usize| {
            let [first, end] = self.core[d];
            let planes = &self.planes[d];
            // Beyond an end the image goes on with the width of the last layer.
            (first == 0 || low[d] >= planes[first])
                && (end + 1 == planes.len() || high[d] <= planes[end])
        };
        if (0..3).all(inside) {
            return Ok(None);
        }
        let mut vertices = mesh.vertices().to_vec();
        let mut triangles = mesh.triangles().to_vec();
        for d in 0..3 {
            let (planes, width) = (&self.planes[d], &self.width[d]);
            for v in &mut vertices {
                let i = planes.partition_point(|p| *p <= v[d]).clamp(1, width.len()) - 1;
                let near = SNAP * (planes[i + 1] - planes[i]);
                if let Some(p) = planes[i..i + 2].iter().find(|p| (*p - v[d]).abs() < near) {
                    v[d] = *p;
                }
            }
            let bends = (1..width.len()).filter(|&i| (width[i] / width[i - 1] - 1.).abs() > 1e-9);
            for plane in bends.map(|i| planes[i]) {
                if plane > low[d] && plane < high[d] {
                    divide(&mut vertices, &mut triangles, d, plane);
                }
            }
        }
        for v in &mut vertices {
            *v = std::array::from_fn(|d| self.shown(grid, d, v[d]));
        }
        let image = CollisionMesh::new(vertices, triangles, MeshPolicy::TwoSidedSurface);
        image
            .map(Some)
            .map_err(|_| Error::MovingGeometry(crate::CutCellError::InsufficientPrecision))
    }

    pub fn in_core(&self, p: Cell) -> bool {
        (0..3).all(|d| (self.core[d][0]..self.core[d][1]).contains(&p[d]))
    }

    /// The plane `normal` · x = `offset` as seen by a voxel outside of the core
    /// that takes its place in the lattice for the real one.
    pub fn plane_in_lattice(
        &self,
        grid: &GridGeometry,
        p: Cell,
        (normal, offset): (Point, f64),
    ) -> Option<(Point, f64)> {
        if self.in_core(p) {
            return None;
        }
        let mut shifted = offset;
        for d in 0..3 {
            let low = grid.origin()[d] + p[d] as f64 * grid.spacing()[d];
            shifted -= normal[d] * (self.planes[d][p[d]] - self.width[d][p[d]] * low);
        }
        Some(([0, 1, 2].map(|d| normal[d] * self.width[d][p[d]]), shifted))
    }

    /// Whether every moving solid keeps its distance to wider voxels.
    pub fn holds(&self, cut: &CutCellGeometry, moves: impl Fn(usize) -> bool) -> bool {
        let grid = cut.geometry();
        (0..cut.body_count()).filter(|&id| moves(id)).all(|id| {
            cut.body_source(id).is_some_and(|mesh| {
                let (low, high): (Point, Point) = mesh.bounds();
                (0..3).all(|d| {
                    let at = |x: f64| (x - grid.origin()[d]) / grid.spacing()[d];
                    let [first, end] = self.core[d];
                    // Beside an outer wall the cut has rules of its own.
                    (first == 0 || at(low[d]) >= first as f64 + CLEARANCE)
                        && (end == grid.counts()[d] || at(high[d]) <= end as f64 - CLEARANCE)
                })
            })
        })
    }
}

/// Divide all triangles along a plane across `d`.
fn divide(vertices: &mut Vec<Point>, triangles: &mut Vec<[usize; 3]>, d: usize, plane: f64) {
    let mut cuts = HashMap::new();
    for t in 0..triangles.len() {
        let corners = triangles[t];
        let side = corners.map(|v| vertices[v][d].total_cmp(&plane) as i8);
        if !(side.contains(&1) && side.contains(&-1)) {
            continue;
        }
        let mut cut = |a: usize, b: usize| {
            let (a, b) = (a.min(b), a.max(b));
            *cuts.entry((a, b)).or_insert_with(|| {
                let [p, q] = [vertices[a], vertices[b]];
                let share = (plane - p[d]) / (q[d] - p[d]);
                let mut middle = std::array::from_fn(|j| p[j] + share * (q[j] - p[j]));
                middle[d] = plane;
                vertices.push(middle);
                vertices.len() - 1
            })
        };
        if let Some(on) = side.iter().position(|s| *s == 0) {
            // Through one corner.
            let [a, b, c] = [0, 1, 2].map(|i| corners[(on + i) % 3]);
            let m = cut(b, c);
            triangles[t] = [a, b, m];
            triangles.push([a, m, c]);
        } else {
            // One corner lies alone on its side.
            let sum = side.iter().sum::<i8>();
            let alone = side.iter().position(|s| *s == -sum).unwrap_or(0);
            let [a, b, c] = [0, 1, 2].map(|i| corners[(alone + i) % 3]);
            let [m, n] = [cut(a, b), cut(a, c)];
            triangles[t] = [a, m, n];
            triangles.push([m, b, c]);
            triangles.push([m, c, n]);
        }
    }
}

impl State {
    /// Width of a layer in units of the lattice.
    pub(crate) fn width(&self, d: usize, i: usize) -> f64 {
        self.stretch.as_ref().map_or(1., |s| s.width(d, i))
    }

    /// A wall patch with its real place and size.
    pub(crate) fn real_wall(&self, wall: &CutCellWall) -> CutCellWall {
        real_wall(&self.grid, self.stretch.as_deref(), wall)
    }

    /// Volume of a voxel in units of the lattice.
    pub(crate) fn size(&self, p: Cell) -> f64 {
        self.stretch.as_ref().map_or(1., |s| s.size(p))
    }

    /// Position of a plane between two layers, or of an end, in m.
    pub(crate) fn plane_m(&self, d: usize, i: usize) -> f64 {
        self.stretch.as_ref().map_or_else(
            || self.grid.origin()[d] + i as f64 * self.grid.spacing()[d],
            |s| s.plane(d, i),
        )
    }

    /// Position of the middle of a layer in m.
    pub(crate) fn middle_m(&self, d: usize, i: usize) -> f64 {
        0.5 * self.plane_m(d, i) + 0.5 * self.plane_m(d, i + 1)
    }

    /// Centre of a face in m.
    pub(crate) fn face_middle_m(&self, axis: Axis, p: Cell) -> Point {
        std::array::from_fn(|d| {
            if d == axis.index() {
                self.plane_m(d, p[d])
            } else {
                self.middle_m(d, p[d])
            }
        })
    }

    /// Share of the low voxel in the distance across a face.
    pub(crate) fn low_share(&self, d: usize, low: usize, high: usize) -> f64 {
        self.stretch.as_ref().map_or(0.5, |s| {
            let [a, b] = [s.width(d, low), s.width(d, high)];
            a / (a + b)
        })
    }

    /// Volume of the domain in m³, including solids.
    pub(crate) fn domain_volume(&self) -> f64 {
        let cells = self
            .stretch
            .as_ref()
            .map_or(self.grid.cell_len() as f64, |s| s.total());
        self.grid.cell_volume() * cells
    }

    /// Turn fluxes per lattice area into speeds. The pressure solver works on
    /// the lattice, where only the densities and these speeds carry the sizes.
    pub(crate) fn unscale(&self, velocity: &mut [Vec<f64>; 3]) {
        let Some(stretch) = &self.stretch else {
            return;
        };
        for axis in Axis::ALL {
            let d = axis.index();
            let dims = self.grid.face_counts(axis);
            let result = crate::parallel::try_for_each_chunk_mut(
                &mut velocity[d],
                crate::observation::CalculationStage::FieldUpdate,
                2048,
                |start, speeds| {
                    crate::parallel::for_each_row_mut(speeds, start, dims, |_, p, speeds| {
                        let mut areas = [0.; 64];
                        for (part, speeds) in speeds.chunks_mut(areas.len()).enumerate() {
                            let p = [p[0] + part * areas.len(), p[1], p[2]];
                            let areas = &mut areas[..speeds.len()];
                            stretch.areas(d, p, areas);
                            for (u, area) in speeds.iter_mut().zip(areas) {
                                *u /= *area;
                            }
                        }
                        Ok::<_, std::convert::Infallible>(())
                    })
                },
            );
            match result {
                Ok(()) => (),
                Err(never) => match never {},
            }
            // Scaling back can change the last bit of a prescribed speed.
            for side in [0, 1] {
                let open = self.open.0[d][side];
                if open.and_then(|face| face.prescribed_speed(side)).is_none() {
                    continue;
                }
                let n = self.grid.counts();
                let [a, b] = [(d + 1) % 3, (d + 2) % 3];
                for i in 0..n[a] * n[b] {
                    let mut p = [0; 3];
                    [p[d], p[a], p[b]] = [side * n[d], i % n[a], i / n[a]];
                    let face = self.grid.face_unchecked(axis, p);
                    velocity[d][face] = self.velocity[d][face];
                }
            }
        }
    }
}

/// See [State::real_wall].
pub(crate) fn real_wall(
    grid: &GridGeometry,
    stretch: Option<&Stretch>,
    wall: &CutCellWall,
) -> CutCellWall {
    let p = super::coordinate(grid, wall.cell);
    match stretch {
        Some(s) if !s.in_core(p) => {
            let center = [0, 1, 2].map(|d| s.real(grid, d, p[d], wall.centroid_m[d]));
            wall.widened(center, [0, 1, 2].map(|d| s.width(d, p[d])))
        }
        _ => *wall,
    }
}

/// Widths that grow in the given number of layers at each end.
#[cfg(test)]
pub(crate) fn sample(lattice: &GridGeometry, wide: [[usize; 2]; 3]) -> Arc<Stretch> {
    let counts = lattice.counts();
    let core = [0, 1, 2].map(|d| [wide[d][0], counts[d] - wide[d][1]]);
    let width = [0, 1, 2].map(|d| {
        let away = |i: usize| core[d][0].saturating_sub(i) + (i + 1).saturating_sub(core[d][1]);
        (0..counts[d])
            .map(|i| 1.2_f64.powi(away(i) as i32))
            .collect()
    });
    Arc::new(Stretch::new(lattice, width, core))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layers_fill_the_box_and_grow_steadily() {
        let grid = StretchedGrid::new(
            0.125,
            [[0., 2.], [1., 2.], [0., 1.]],
            [[-3., 9.], [1., 7.5], [0., 1.]],
            1.2,
        )
        .unwrap();
        let mut volume = 1.;
        for axis in Axis::ALL {
            let planes = grid.planes_m(axis);
            assert_eq!(planes.len(), grid.counts()[axis.index()] + 1);
            let widths = planes.windows(2).map(|w| w[1] - w[0]).collect::<Vec<_>>();
            for pair in widths.windows(2) {
                let ratio = pair[1] / pair[0];
                assert!(ratio < 1.2001 && ratio > 1. / 1.2001, "{ratio}");
            }
            volume *= planes[planes.len() - 1] - planes[0];
        }
        assert!((volume - 12. * 6.5).abs() < 1e-9);
        assert!((grid.planes_m(Axis::X)[0] + 3.).abs() < 1e-12);
        let cells = grid.lattice();
        let sum = (0..grid.cell_len())
            .map(|i| {
                let p = super::super::coordinate(cells, i);
                grid.cell_volume_m3(p).unwrap()
            })
            .sum::<f64>();
        assert!((sum - volume).abs() < 1e-9);
        // The core agrees with the lattice in every bit.
        for i in 0..grid.cell_len() {
            let p = super::super::coordinate(cells, i);
            if grid.stretch.in_core(p) {
                let face = cells.face_position(Axis::X, p).unwrap()[0];
                assert_eq!(grid.planes_m(Axis::X)[p[0]], face);
            }
        }
    }

    #[test]
    fn a_body_in_uneven_layers_keeps_its_volume_and_its_surface() {
        // Narrow layers around 0.4 and 1.3 on X, and in the middle of Y and Z.
        let planes = |narrow: &[f64]| {
            let mut planes = vec![0.];
            while *planes.last().unwrap() < 2. {
                let x = *planes.last().unwrap();
                let from = narrow.iter().map(|n| (x - n).abs()).fold(2., f64::min);
                planes.push(x + (0.05_f64).max(0.2 * from));
            }
            planes
        };
        let [x, y] = [planes(&[0.4, 1.3]), planes(&[0.9])];
        let grid = StretchedGrid::from_planes([&x, &y, &y]).unwrap();
        for (given, axis) in [(&x, Axis::X), (&y, Axis::Y)] {
            for (a, b) in given.iter().zip(grid.planes_m(axis)) {
                assert!((a - b).abs() < 1e-12, "{a} {b}");
            }
        }
        // A tilted box with a wedge on one side.
        let vertices = [
            [-0.6, -0.3],
            [0.5, -0.3],
            [0.75, 0.],
            [0.5, 0.3],
            [-0.6, 0.3],
        ];
        let (sin, cos) = 0.3_f64.sin_cos();
        let vertices = [-0.4, 0.45]
            .iter()
            .flat_map(|&z| {
                vertices.map(|[x, y]| [0.95 + cos * x - sin * y, 0.93 + sin * x + cos * y, 0.9 + z])
            })
            .collect::<Vec<_>>();
        let mut faces = Vec::new();
        for i in 1..4 {
            faces.extend([[0, i + 1, i], [5, 5 + i, 6 + i]]);
        }
        for i in 0..5 {
            let j = (i + 1) % 5;
            faces.extend([[i, j, 5 + j], [i, 5 + j, 5 + i]]);
        }
        let mesh = CollisionMesh::new(vertices, faces, MeshPolicy::ConvexSolid).unwrap();
        let image = grid.stretch.image(grid.lattice(), &mesh).unwrap().unwrap();
        assert!(image.triangles().len() > 5 * mesh.triangles().len());
        let cut = CutCellGeometry::from_fragmented_bodies(
            grid.lattice(),
            &[&image],
            Default::default(),
            1 << 30,
        )
        .unwrap();
        let section = 1.1 * 0.6 + 0.5 * 0.6 * 0.25;
        let full = grid.lattice().cell_volume();
        let solid = (0..grid.cell_len()).map(|i| {
            let p = super::super::coordinate(grid.lattice(), i);
            (full - cut.fluid_volumes()[i]) * grid.stretch.size(p)
        });
        let solid = solid.sum::<f64>();
        assert!((solid - 0.85 * section).abs() < 1e-9, "{solid}");
        // Every patch lies in the plane of a side of the real body.
        let mut sum = [0.; 3];
        let mut area = 0.;
        let mut volume = 0.;
        for wall in cut.walls() {
            let wall = real_wall(grid.lattice(), Some(&grid.stretch), wall);
            let [a, x] = [wall.area_vector_m2, wall.centroid_m];
            let size = a[0].hypot(a[1]).hypot(a[2]);
            let near = mesh.triangles().iter().any(|t| {
                let [p, q, r] = t.map(|v| mesh.vertices()[v]);
                let [u, v] = [q, r].map(|q| [0, 1, 2].map(|d| q[d] - p[d]));
                let n = [0, 1, 2].map(|d| {
                    let (e, f) = ((d + 1) % 3, (d + 2) % 3);
                    u[e] * v[f] - u[f] * v[e]
                });
                let length = n[0].hypot(n[1]).hypot(n[2]);
                let dot = |w: [f64; 3]| (0..3).map(|d| n[d] * w[d]).sum::<f64>() / length;
                dot([0, 1, 2].map(|d| x[d] - p[d])).abs() < 1e-7
                    && (dot(a).abs() / size - 1.).abs() < 1e-7
            });
            assert!(near, "{wall:?}");
            for d in 0..3 {
                sum[d] += a[d];
                volume += a[d] * x[d] / 3.;
            }
            area += size;
        }
        assert!(sum.iter().all(|s| s.abs() < 1e-9), "{sum:?}");
        assert!((volume - solid).abs() < 1e-9, "{volume}");
        let around = 1.1 + 0.6 + 1.1 + 2. * 0.25_f64.hypot(0.3);
        let expected = 2. * section + 0.85 * around;
        assert!((area - expected).abs() < 1e-8, "{area} {expected}");
    }

    #[test]
    fn unusable_planes_are_rejected() {
        let good = [0., 1., 2., 3.2];
        for bad in [
            &[0.][..],
            &[0., 1., 1.],
            &[0., 1., 0.5],
            &[0., 1., 2.6],
            &[0., f64::NAN, 2.],
            &[0., 0.1, 0.2],
        ] {
            assert!(
                StretchedGrid::from_planes([&good, bad, &good]).is_err(),
                "{bad:?}"
            );
        }
        assert!(StretchedGrid::from_planes([&good; 3]).is_ok());
    }

    #[test]
    fn a_grid_without_wider_layers_has_only_unit_factors() {
        let whole = [[0., 1.]; 3];
        let grid = StretchedGrid::new(0.25, whole, whole, 1.1).unwrap();
        assert_eq!(grid.counts(), [4; 3]);
        assert_eq!(grid.stretch.total(), 64.);
        let widths = (0..3).flat_map(|d| grid.stretch.widths(d));
        assert!(widths.copied().all(|w| w == 1.));
    }

    #[test]
    fn unusable_boxes_are_rejected() {
        let core = [[0., 1.]; 3];
        for (h, domain, growth) in [
            (0.3, [[0., 1.]; 3], 1.1),
            (0.25, [[0.5, 1.]; 3], 1.1),
            (0.25, [[-0.1, 1.]; 3], 1.1),
            (0.25, [[-3., 1.]; 3], 1.),
            (0.25, [[-3., 1.]; 3], 1.6),
            (f64::NAN, [[-3., 1.]; 3], 1.1),
        ] {
            assert!(StretchedGrid::new(h, core, domain, growth).is_err());
        }
    }
}
