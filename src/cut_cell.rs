//! Static closed solids on a Cartesian MAC grid. Integrate oriented boundary
//! patches in lattice coordinates, then publish shared face and cell measures
//! in SI units. A positive-volume cell must represent one fluid region.
mod clipping;
mod closed;
mod prism;

use crate::voxel_material::supports_counts;
use crate::{Axis, CollisionMesh, GridGeometry, MeshPolicy};
use std::{array, fmt, sync::Arc};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CutCellError {
    UnsupportedGrid,
    NonConvexMesh,
    InvalidShell,
    IntersectingTriangles,
    ExteriorClearance,
    RasterizationLimit,
    CapacityOverflow,
    AllocationFailed,
    BufferLimit { required: usize, limit: usize },
    InsufficientPrecision,
    UnresolvedCell { cell: usize },
    DisconnectedFluid,
}

impl fmt::Display for CutCellError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedGrid => f.write_str("unsupported cut-cell grid resolution"),
            Self::InvalidShell => f.write_str(
                "expected one closed, consistently wound manifold without unused vertices and an exact extrusion for a periodic prism",
            ),
            Self::IntersectingTriangles => f.write_str(
                "nonincident mesh features intersect or cannot be separated at this precision",
            ),
            Self::NonConvexMesh => f.write_str("cut cells require a validated closed convex mesh"),
            Self::ExteriorClearance => f.write_str(
                "leave at least one clear cell around the mesh except at both ends of a periodic prism, which must coincide with the period planes",
            ),
            Self::RasterizationLimit => f.write_str("cut-cell geometry work limit exceeded"),
            Self::CapacityOverflow => f.write_str("cut-cell buffer size overflow"),
            Self::AllocationFailed => f.write_str("could not allocate cut-cell buffers"),
            Self::BufferLimit { required, limit } => write!(
                f,
                "cut-cell buffers require {required} bytes, limit is {limit}"
            ),
            Self::InsufficientPrecision => {
                f.write_str("insufficient precision for conservative cut-cell geometry")
            }
            Self::UnresolvedCell { cell } => {
                write!(f, "fluid geometry cannot be resolved in cell {cell}")
            }
            Self::DisconnectedFluid => {
                f.write_str("cut cells require one face-connected fluid region")
            }
        }
    }
}
impl std::error::Error for CutCellError {}

/// One planar fragment of a source triangle or extruded edge, on the wet side.
/// A cell can have multiple fragments, including multiple coplanar fragments.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CutCellWall {
    /// X-fast flat index of the adjoining fluid cell.
    pub cell: usize,
    pub centroid_m: [f64; 3],
    /// Unit normal directed out of the solid, multiplied by patch area.
    pub area_vector_m2: [f64; 3],
    covariance: [f64; 6],
}

impl CutCellWall {
    /// Area average of (x − centroid) ⊗ (x − centroid) in square metres.
    /// This supplies the within-patch moment for affine pressure traction.
    pub fn covariance_m2(&self) -> [[f64; 3]; 3] {
        let [xx, xy, xz, yy, yz, zz] = self.covariance;
        [[xx, xy, xz], [xy, yy, yz], [xz, yz, zz]]
    }
}

const UPPER: [(usize, usize); 6] = [(0, 0), (0, 1), (0, 2), (1, 1), (1, 2), (2, 2)];

#[derive(Debug, PartialEq)]
struct Fields {
    source: CollisionMesh,
    spanning_axis: Option<Axis>,
    construction_bytes: usize,
    grid: GridGeometry,
    volumes: Vec<f64>,
    areas: [Vec<f64>; 3],
    walls: Vec<CutCellWall>,
    // Sparse index into walls, in cell order. Preserve the original
    // patch order used for integration and load reporting.
    prism_pairs: Vec<[u32; 2]>,
    dry: Vec<u32>,
    solid_volume_m3: f64,
    solid_centroid_m: [f64; 3],
}

/// Immutable cut geometry. Cloning shares all payloads. The validated
/// mesh is retained for source-independent recording and replay.
#[derive(Debug, Clone, PartialEq)]
pub struct CutCellGeometry(Arc<Fields>);

impl CutCellGeometry {
    /// Clip an admitted convex mesh with at least one cell of clearance on
    /// every side. A wall exactly on a grid plane belongs to the wet cell.
    /// The limit gates managed vector capacities, including constructor scratch.
    /// It excludes the borrowed inputs, bounded stack, allocator and Arc metadata.
    ///
    /// Lattice coordinates within 16 scaled machine epsilons of a grid plane
    /// are treated as incident. Clipping is bounded to eight million polygon
    /// visits across all three axes. Unresolvable volumes, disconnected
    /// subcells and failure of local or global closure reject the geometry.
    pub fn from_convex_mesh(
        grid: &GridGeometry,
        mesh: &CollisionMesh,
        limit: usize,
    ) -> Result<Self, CutCellError> {
        if !supports_counts(grid) {
            return Err(CutCellError::UnsupportedGrid);
        }
        if mesh.policy() != MeshPolicy::ConvexSolid {
            return Err(CutCellError::NonConvexMesh);
        }
        Self::from_closed_mesh(grid, mesh, limit)
    }

    /// Integrate a connected, closed shell. Surface policy requires an
    /// independent manifold and intersection check. A concavity must be
    /// resolved by the grid, with one certified fluid region per cut cell.
    pub fn from_closed_mesh(
        grid: &GridGeometry,
        mesh: &CollisionMesh,
        limit: usize,
    ) -> Result<Self, CutCellError> {
        Self::build(grid, mesh, None, limit)
    }

    /// Clip a closed [convex solid](MeshPolicy::ConvexSolid) extruded through
    /// one full period. Both caps must lie on the period planes, leaving one
    /// cell of clearance on each of the other four sides. The solver must be
    /// periodic along `axis`. Caps remain in the source mesh but never produce
    /// wall loads. Side patches are rectangles independent of side diagonals.
    ///
    /// A tapered or skew shell returns [CutCellError::InvalidShell]. Grid
    /// incidence, subcell connectivity, precision and memory accounting follow
    /// [Self::from_convex_mesh], with at most eight million side rectangles.
    pub fn from_periodic_prism(
        grid: &GridGeometry,
        mesh: &CollisionMesh,
        axis: Axis,
        limit: usize,
    ) -> Result<Self, CutCellError> {
        Self::build(grid, mesh, Some(axis), limit)
    }

    fn build(
        grid: &GridGeometry,
        mesh: &CollisionMesh,
        spanning_axis: Option<Axis>,
        limit: usize,
    ) -> Result<Self, CutCellError> {
        if !supports_counts(grid) {
            return Err(CutCellError::UnsupportedGrid);
        }
        if spanning_axis.is_some() && mesh.policy() != MeshPolicy::ConvexSolid {
            return Err(CutCellError::NonConvexMesh);
        }
        let scale = Scale::new(grid)?;
        let (lo, hi) = mesh.bounds();
        let a = scale.lattice(lo);
        let b = scale.lattice(hi);
        if (0..3).any(|d| {
            if Some(Axis::ALL[d]) == spanning_axis {
                a[d] != 0.0 || b[d] != grid.counts()[d] as f64
            } else {
                a[d] < 1.0 || b[d] > (grid.counts()[d] - 1) as f64
            }
        }) {
            return Err(CutCellError::ExteriorClearance);
        }
        let mut budget = Budget { used: 0, limit };
        let validation_bytes = if mesh.policy() == MeshPolicy::TwoSidedSurface {
            closed::validate(mesh, &scale, &mut budget)?;
            std::mem::take(&mut budget.used)
        } else {
            0
        };
        budget.charge(mesh.compact_bytes())?;
        let source = mesh
            .compact_copy()
            .map_err(|_| CutCellError::AllocationFailed)?;
        budget.charge(source.allocated_bytes())?;
        let mut fields = Fields {
            source,
            spanning_axis,
            construction_bytes: 0,
            grid: grid.clone(),
            volumes: budget.zeros(grid.cell_len())?,
            areas: [
                budget.zeros(grid.face_len(Axis::X))?,
                budget.zeros(grid.face_len(Axis::Y))?,
                budget.zeros(grid.face_len(Axis::Z))?,
            ],
            walls: Vec::new(),
            prism_pairs: Vec::new(),
            dry: Vec::new(),
            solid_volume_m3: 0.0,
            solid_centroid_m: [0.0; 3],
        };
        let mut cells = budget.zeros::<Cell>(grid.cell_len())?;
        let emit = |p: [usize; 3], patch: clipping::Patch<'_>| {
            let i = grid.cell_unchecked(p);
            let physical = array::from_fn(|d| patch.area[d] * scale.face[d]);
            let covariance = array::from_fn(|k| {
                let (x, y) = UPPER[k];
                patch.covariance[k] * scale.h[x] * scale.h[y]
            });
            if physical.iter().chain(&covariance).any(|v| !v.is_finite()) || physical == [0.0; 3] {
                return Err(CutCellError::InsufficientPrecision);
            }
            budget.push(
                &mut fields.walls,
                CutCellWall {
                    cell: i,
                    centroid_m: scale.world(patch.center),
                    area_vector_m2: physical,
                    covariance,
                },
            )?;
            cells[i].record(p, &patch);
            for axis in Axis::ALL {
                let d = axis.index();
                let mut high = p;
                high[d] += 1;
                fields.areas[d][grid.face_unchecked(axis, high)] += patch.area[d];
                fields.volumes[i] += patch.area[d] * (patch.center[d] - (p[d] as f64 + 0.5));
            }
            Ok(())
        };
        let (volume, centroid) = match spanning_axis {
            Some(axis) => prism::integrate(mesh, grid, &scale, axis, emit),
            None => clipping::integrate(mesh, &scale, emit),
        }?;
        fields.solid_centroid_m = scale.world(centroid);
        fields.solid_volume_m3 = volume * grid.cell_volume();
        if !fields.solid_volume_m3.is_normal() {
            return Err(CutCellError::InsufficientPrecision);
        }
        fields.finish(&scale, &cells, volume, &mut budget)?;
        let pair_peak = if spanning_axis.is_some() {
            fields.index_prism_pairs(&mut budget)?
        } else {
            0
        };
        fields.check_connectivity(&mut cells, &mut budget)?;
        fields.construction_bytes = budget.used.max(validation_bytes).max(pair_peak);
        Ok(Self(Arc::new(fields)))
    }

    /// Original indexed triangles in metres, including their admission policy.
    pub fn source_mesh(&self) -> &CollisionMesh {
        &self.0.source
    }

    /// Axis along which the solid continues through both periodic faces.
    pub fn spanning_axis(&self) -> Option<Axis> {
        self.0.spanning_axis
    }

    /// Peak managed array charge during construction, excluding borrowed inputs.
    pub fn construction_bytes(&self) -> usize {
        self.0.construction_bytes
    }

    pub fn geometry(&self) -> &GridGeometry {
        &self.0.grid
    }
    /// Cubic metres per cell. Dry cells are exactly zero.
    pub fn fluid_volumes(&self) -> &[f64] {
        &self.0.volumes
    }
    /// Square metres per MAC face. A face shared by two cells has one entry.
    pub fn open_areas(&self, axis: Axis) -> &[f64] {
        &self.0.areas[axis.index()]
    }
    pub fn walls(&self) -> &[CutCellWall] {
        &self.0.walls
    }
    pub(crate) fn prism_pair(&self, cell: usize) -> Option<[&CutCellWall; 2]> {
        let walls = self.walls();
        let pairs = &self.0.prism_pairs;
        let i = pairs
            .binary_search_by_key(&cell, |p| walls[p[0] as usize].cell)
            .ok()?;
        Some(pairs[i].map(|k| &walls[k as usize]))
    }
    pub fn solid_volume_m3(&self) -> f64 {
        self.0.solid_volume_m3
    }
    pub fn solid_centroid_m(&self) -> [f64; 3] {
        self.0.solid_centroid_m
    }
    /// Number of fully dry cells. A valid subcell solid can have none.
    pub fn occupied_count(&self) -> usize {
        self.0.dry.len()
    }
    pub fn dry_cells(&self) -> impl ExactSizeIterator<Item = [usize; 3]> + '_ {
        let counts = self.geometry().counts();
        self.0
            .dry
            .iter()
            .map(move |&i| coordinate(counts, i as usize))
    }
    /// Retained vector capacities. Count this payload once across clones.
    pub fn allocated_bytes(&self) -> usize {
        (self.0.volumes.capacity() + self.0.areas.iter().map(Vec::capacity).sum::<usize>())
            * size_of::<f64>()
            + self.0.walls.capacity() * size_of::<CutCellWall>()
            + self.0.prism_pairs.capacity() * size_of::<[u32; 2]>()
            + self.0.dry.capacity() * size_of::<u32>()
            + self.0.source.allocated_bytes()
    }
}

fn coordinate([nx, ny, _]: [usize; 3], i: usize) -> [usize; 3] {
    [i % nx, i / nx % ny, i / (nx * ny)]
}

struct Scale {
    origin: [f64; 3],
    h: [f64; 3],
    face: [f64; 3],
}

impl Scale {
    fn new(grid: &GridGeometry) -> Result<Self, CutCellError> {
        let origin = grid.origin();
        let h = grid.spacing();
        let face: [f64; 3] = array::from_fn(|d| h[(d + 1) % 3] * h[(d + 2) % 3]);
        // The published world-space wall centroids must still resolve
        // positions to one hundred-millionth of a cell on each axis.
        if !grid.cell_volume().is_normal()
            || (0..3).any(|d| {
                !face[d].is_normal()
                    || origin[d].abs().max(grid.upper()[d].abs()) * f64::EPSILON > h[d] * 1.0e-8
            })
        {
            return Err(CutCellError::InsufficientPrecision);
        }
        Ok(Self { origin, h, face })
    }
    fn lattice(&self, p: [f64; 3]) -> [f64; 3] {
        array::from_fn(|d| {
            let q = (p[d] - self.origin[d]) / self.h[d];
            if p[d] == self.origin[d] + q.round() * self.h[d] {
                q.round()
            } else {
                grid_incident(q)
            }
        })
    }
    fn world(&self, p: [f64; 3]) -> [f64; 3] {
        array::from_fn(|d| self.origin[d] + p[d] * self.h[d])
    }
}

fn grid_incident(q: f64) -> f64 {
    if (q - q.round()).abs() <= 16.0 * f64::EPSILON * q.abs().max(1.0) {
        q.round()
    } else {
        q
    }
}

// Coordinates in a clipping pass are bounded by the longest grid axis.
// Permit cancellation at the endpoints only, never pad a surviving aperture.
const ROUND: f64 = 4096.0 * f64::EPSILON;

fn aperture(raw: f64) -> Result<f64, CutCellError> {
    if raw.abs() <= ROUND {
        Ok(0.0)
    } else if (raw - 1.0).abs() <= ROUND {
        Ok(1.0)
    } else if (0.0..1.0).contains(&raw) {
        Ok(raw)
    } else {
        Err(CutCellError::InsufficientPrecision)
    }
}

impl Fields {
    fn index_prism_pairs(&mut self, budget: &mut Budget) -> Result<usize, CutCellError> {
        let count = u32::try_from(self.walls.len()).map_err(|_| CutCellError::CapacityOverflow)?;
        let mut ids = Vec::new();
        budget.reserve(&mut ids, self.walls.len())?;
        ids.extend(0..count);
        let cell = |&id: &u32| self.walls[id as usize].cell;
        ids.sort_unstable_by_key(cell);
        for group in ids.chunk_by(|a, b| cell(a) == cell(b)) {
            if let &[a, b] = group {
                budget.push(&mut self.prism_pairs, [a.min(b), a.max(b)])?;
            }
        }
        let peak = budget.used;
        budget.used -= ids.capacity() * size_of::<u32>();
        Ok(peak)
    }

    fn finish(
        &mut self,
        scale: &Scale,
        cells: &[Cell],
        reference_volume: f64,
        budget: &mut Budget,
    ) -> Result<(), CutCellError> {
        let grid = &self.grid;
        let convex = self.source.policy() == MeshPolicy::ConvexSolid;
        let mut integral = Sum::default();
        // A column starts fully open. Projected wall area is the jump in
        // open area across each cell. March in X-fast order, so the low face
        // is already integrated in all three directions.
        for (i, cell) in cells.iter().enumerate() {
            let p = coordinate(grid.counts(), i);
            let mut moment = -self.volumes[i];
            for axis in Axis::ALL {
                if self.spanning_axis == Some(axis) {
                    continue;
                }
                let d = axis.index();
                let lo = grid.face_unchecked(axis, p);
                let mut next = p;
                next[d] += 1;
                let hi = grid.face_unchecked(axis, next);
                let areas = &mut self.areas[d];
                if p[d] == 0 {
                    areas[lo] = 1.0;
                }
                areas[hi] = aperture(areas[lo] + areas[hi])?;
                if next[d] == grid.counts()[d] && areas[hi] != 1.0 {
                    return Err(CutCellError::InsufficientPrecision);
                }
                if cell.interior && convex {
                    // Convexity closes a square exactly when all four corners
                    // are covered. A lost open sliver is a precision failure.
                    let high = [0xaa, 0xcc, 0xf0][d];
                    if (cell.wet & high != 0) != (areas[hi] > 0.0)
                        || (cell.wet & !high != 0) != (areas[lo] > 0.0)
                    {
                        return Err(CutCellError::UnresolvedCell { cell: i });
                    }
                }
                moment += 0.5 * (areas[lo] + areas[hi]);
            }
            // Apply the divergence theorem in the cross-section for an
            // extrusion. Its wet fraction also gives both span apertures,
            // including the two copies at the periodic seam.
            let fraction = if let Some(axis) = self.spanning_axis {
                let fraction = aperture(moment / 2.0)?;
                let d = axis.index();
                let lo = grid.face_unchecked(axis, p);
                let mut next = p;
                next[d] += 1;
                let hi = grid.face_unchecked(axis, next);
                if p[d] != 0 && self.areas[d][lo] != fraction {
                    return Err(CutCellError::InsufficientPrecision);
                }
                self.areas[d][lo] = fraction;
                self.areas[d][hi] = fraction;
                fraction
            } else {
                aperture(moment / 3.0)?
            };
            if cell.interior {
                // A point strictly on the fluid side of every local facet
                // can see every fluid point. A ray from it cannot leave
                // solid again, so it certifies one connected fluid region.
                let connected = if convex {
                    cell.connected()
                } else {
                    cell.excluded != u8::MAX
                };
                if fraction == 0.0 || fraction == 1.0 || !connected {
                    return Err(CutCellError::UnresolvedCell { cell: i });
                }
            } else if fraction != 0.0 && fraction != 1.0 {
                return Err(CutCellError::InsufficientPrecision);
            }
            if fraction == 0.0 {
                if cell.wet != 0 {
                    return Err(CutCellError::UnresolvedCell { cell: i });
                }
                budget.push(&mut self.dry, i as u32)?;
            }
            self.volumes[i] = fraction * grid.cell_volume();
            if fraction > 0.0 && !self.volumes[i].is_normal() {
                return Err(CutCellError::InsufficientPrecision);
            }
            integral.add(1.0 - fraction);
        }
        if integral.value() <= 0.0
            || (integral.value() - reference_volume).abs()
                > 16.0 * ROUND * reference_volume.max(1.0)
        {
            return Err(CutCellError::InsufficientPrecision);
        }
        for (area, scale) in self.areas.iter_mut().zip(scale.face) {
            for value in area {
                let m2 = *value * scale;
                if *value > 0.0 && !m2.is_normal() {
                    return Err(CutCellError::InsufficientPrecision);
                }
                *value = m2;
            }
        }
        Ok(())
    }

    fn check_connectivity(
        &self,
        cells: &mut [Cell],
        budget: &mut Budget,
    ) -> Result<(), CutCellError> {
        let grid = &self.grid;
        let counts = grid.counts();
        let wet = cells.len() - self.dry.len();
        let mut queue = Vec::<u32>::new();
        budget.reserve(&mut queue, wet)?;
        queue.push(0);
        cells[0].visited = true;
        let mut head = 0;
        while head < queue.len() {
            let p = coordinate(counts, queue[head] as usize);
            head += 1;
            for axis in Axis::ALL {
                let d = axis.index();
                for positive in [false, true] {
                    if (positive && p[d] + 1 == counts[d]) || (!positive && p[d] == 0) {
                        continue;
                    }
                    let mut neighbor = p;
                    neighbor[d] = if positive { p[d] + 1 } else { p[d] - 1 };
                    let face = if positive { neighbor } else { p };
                    if self.areas[d][grid.face_unchecked(axis, face)] == 0.0 {
                        continue;
                    }
                    let j = grid.cell_unchecked(neighbor);
                    if self.volumes[j] == 0.0 {
                        return Err(CutCellError::InsufficientPrecision);
                    }
                    if !cells[j].visited {
                        cells[j].visited = true;
                        queue.push(j as u32);
                    }
                }
            }
        }
        if queue.len() != wet {
            return Err(CutCellError::DisconnectedFluid);
        }
        Ok(())
    }
}

// Each fluid point outside a convex solid can reach a corner in a separating
// half-space. Link corners along uncut cube edges to certify that one pressure
// unknown cannot bridge two disconnected fluid pockets.
#[derive(Clone, Copy, Default)]
struct Cell {
    wet: u8,
    excluded: u8,
    crossed: u16,
    interior: bool,
    visited: bool,
}

impl Cell {
    fn record(&mut self, p: [usize; 3], patch: &clipping::Patch<'_>) {
        let local = |v: [f64; 3]| -> [f64; 3] { array::from_fn(|d| v[d] - p[d] as f64) };
        let c = local(patch.center);
        let a = patch.area;
        let tol = ROUND * a.iter().map(|v| v.abs()).sum::<f64>();
        for corner in 0..8 {
            let dist = (0..3)
                .map(|d| (f64::from((corner >> d) & 1) - c[d]) * a[d])
                .sum::<f64>();
            if dist > tol {
                self.wet |= 1 << corner;
            } else if !patch.aligned {
                self.excluded |= 1 << corner;
            }
        }
        self.interior |= !patch.aligned;
        for &vertex in patch.points {
            let q = local(vertex);
            for d in 0..3 {
                let b = q[(d + 1) % 3];
                let c = q[(d + 2) % 3];
                if (b == 0.0 || b == 1.0) && (c == 0.0 || c == 1.0) {
                    self.crossed |= 1 << (4 * d + b as usize + 2 * c as usize);
                }
            }
        }
    }

    fn connected(&self) -> bool {
        if self.wet == 0 {
            return false;
        }
        let mut seen = 1_u8 << self.wet.trailing_zeros();
        loop {
            let before = seen;
            for d in 0..3 {
                for edge in 0..4 {
                    if self.crossed & (1 << (4 * d + edge)) != 0 {
                        continue;
                    }
                    let low = ((edge & 1) << ((d + 1) % 3)) | ((edge >> 1) << ((d + 2) % 3));
                    let pair = (1 << low) | (1 << (low | (1 << d)));
                    if seen & pair != 0 {
                        seen |= self.wet & pair;
                    }
                }
            }
            if seen == before {
                return seen == self.wet;
            }
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Sum {
    sum: f64,
    error: f64,
}

impl Sum {
    fn add(&mut self, v: f64) {
        let t = self.sum + v;
        self.error += if self.sum.abs() >= v.abs() {
            (self.sum - t) + v
        } else {
            (v - t) + self.sum
        };
        self.sum = t;
    }
    fn value(self) -> f64 {
        self.sum + self.error
    }
}

struct Budget {
    used: usize,
    limit: usize,
}

impl Budget {
    fn charge(&mut self, required: usize) -> Result<(), CutCellError> {
        if required > self.limit {
            return Err(CutCellError::BufferLimit {
                required,
                limit: self.limit,
            });
        }
        self.used = required;
        Ok(())
    }
    fn reserve<T>(&mut self, v: &mut Vec<T>, n: usize) -> Result<(), CutCellError> {
        let base = self.used - v.capacity() * size_of::<T>();
        let check = |count: usize| {
            let required = count
                .checked_mul(size_of::<T>())
                .and_then(|n| base.checked_add(n))
                .ok_or(CutCellError::CapacityOverflow)?;
            if required > self.limit {
                return Err(CutCellError::BufferLimit {
                    required,
                    limit: self.limit,
                });
            }
            Ok(required)
        };
        check(n)?;
        v.try_reserve_exact(n - v.len())
            .map_err(|_| CutCellError::AllocationFailed)?;
        self.used = check(v.capacity())?;
        Ok(())
    }
    fn zeros<T: Default + Copy>(&mut self, len: usize) -> Result<Vec<T>, CutCellError> {
        let mut v = Vec::new();
        self.reserve(&mut v, len)?;
        v.resize(len, T::default());
        Ok(v)
    }
    fn push<T>(&mut self, v: &mut Vec<T>, value: T) -> Result<(), CutCellError> {
        if v.len() == v.capacity() {
            let capacity = v
                .len()
                .checked_mul(2)
                .ok_or(CutCellError::CapacityOverflow)?
                .max(16);
            self.reserve(v, capacity)?;
        }
        v.push(value);
        Ok(())
    }
}
