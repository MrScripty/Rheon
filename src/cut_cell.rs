//! Static closed solids on a Cartesian MAC grid. Integrate oriented boundary
//! patches in lattice coordinates, then publish shared face and cell measures
//! in SI units. A positive-volume cell must represent one fluid region.
mod clipping;
mod closed;
pub(crate) mod fragments;
mod prism;
mod sets;
pub(crate) mod swept;

use crate::voxel_material::supports_counts;
use crate::{Axis, CollisionMesh, GridGeometry, MeshPolicy};
use std::{array, fmt, sync::Arc};

/// Bounds assembly checks and stack-resident pose and motion tables.
pub(crate) const MAX_CUT_BODIES: usize = 16;
/// Maximum number of separately conserved fluid controls in one voxel.
pub(crate) const MAX_PARTS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CutCellError {
    UnsupportedGrid,
    NonConvexMesh,
    BodyClearance,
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
            Self::BodyClearance => f.write_str("could not certify a full cell of clearance between swept solids"),
            Self::NonConvexMesh => f.write_str("cut cells require a validated closed convex mesh"),
            Self::ExteriorClearance => f.write_str(
                "leave at least one clear cell between the mesh and each outer wall that it may not cross. The ends of a periodic prism must coincide with the period planes",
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

    fn convert_to_si(&mut self, scale: &Scale) -> Result<(), CutCellError> {
        self.centroid_m = scale.world(self.centroid_m);
        self.area_vector_m2 = array::from_fn(|d| self.area_vector_m2[d] * scale.face[d]);
        self.covariance = array::from_fn(|k| {
            let (x, y) = UPPER[k];
            self.covariance[k] * scale.h[x] * scale.h[y]
        });
        if self
            .area_vector_m2
            .iter()
            .chain(&self.covariance)
            .any(|v| !v.is_finite())
            || self.area_vector_m2 == [0.0; 3]
        {
            return Err(CutCellError::InsufficientPrecision);
        }
        Ok(())
    }
}

/// Outer walls of the tank that a solid may cross, as `[axis][low/high]`.
/// The part of the solid outside of the grid has no effect on the fluid.
pub(crate) type Crossed = [[bool; 2]; 3];

/// What a cut needs to know about the outer walls of its tank.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Exterior {
    /// Solids may pass through these walls.
    pub crossed: Crossed,
    /// Fluid can enter and leave here at a given pressure. With at least one
    /// such wall solids may divide the fluid into regions, if each of them
    /// reaches one.
    pub outlets: Crossed,
}

/// Longest part of a solid outside of the grid, in cells.
pub(crate) const OVERHANG: usize = 1024;

/// Whether bounds in lattice units keep one clear cell to every outer wall
/// that the solid may not cross.
fn clears(lo: [f64; 3], hi: [f64; 3], counts: [usize; 3], crossed: Crossed) -> bool {
    let far = OVERHANG as f64;
    (0..3).all(|d| {
        let [low, high] = crossed[d];
        lo[d] >= if low { -far } else { 1. }
            && hi[d] <= counts[d] as f64 + if high { far } else { -1. }
    })
}

const UPPER: [(usize, usize); 6] = [(0, 0), (0, 1), (0, 2), (1, 1), (1, 2), (2, 2)];

#[derive(Debug, PartialEq)]
struct Fields {
    source: CollisionMesh,
    bodies: Vec<sets::Body>,
    fragment_source: fragments::Source,
    spanning_axis: Option<Axis>,
    exterior: Exterior,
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
#[derive(Debug, Clone)]
pub struct CutCellGeometry(Arc<Fields>);

impl PartialEq for CutCellGeometry {
    fn eq(&self, other: &Self) -> bool {
        // Most pairs share their fields, which are long to compare.
        Arc::ptr_eq(&self.0, &other.0) || self.0 == other.0
    }
}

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
    /// Each surface-policy cut needs a point strictly on the wet side of
    /// all its interior facets. An inconclusive search rejects the cell.
    pub fn from_closed_mesh(
        grid: &GridGeometry,
        mesh: &CollisionMesh,
        limit: usize,
    ) -> Result<Self, CutCellError> {
        Self::build(grid, mesh, None, None, Exterior::default(), limit)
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
        Self::build(grid, mesh, Some(axis), None, Exterior::default(), limit)
    }

    fn build(
        grid: &GridGeometry,
        mesh: &CollisionMesh,
        spanning_axis: Option<Axis>,
        fragmented: Option<fragments::Source>,
        exterior: Exterior,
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
        let prism = fragmented.as_ref().is_some_and(fragments::Source::is_prism);
        let clear = if spanning_axis.is_none() && !prism {
            clears(a, b, grid.counts(), exterior.crossed)
        } else {
            (0..3).all(|d| {
                let n = grid.counts()[d] as f64;
                if Some(Axis::ALL[d]) == spanning_axis {
                    a[d] == 0. && b[d] == n
                } else if prism && d == 1 {
                    a[d] > 0. && b[d] < n
                } else {
                    a[d] >= 1. && b[d] <= n - 1.
                }
            })
        };
        if !clear {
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
        Self::rasterize(
            grid,
            source,
            Vec::new(),
            spanning_axis,
            fragmented,
            exterior,
            budget,
            validation_bytes,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn rasterize(
        grid: &GridGeometry,
        source: CollisionMesh,
        bodies: Vec<sets::Body>,
        spanning_axis: Option<Axis>,
        fragmented: Option<fragments::Source>,
        exterior: Exterior,
        mut budget: Budget,
        validation_bytes: usize,
    ) -> Result<Self, CutCellError> {
        let scale = Scale::new(grid)?;
        let mut fields = Fields {
            source,
            bodies,
            fragment_source: fragmented.unwrap_or_else(fragments::Source::strict),
            spanning_axis,
            exterior,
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
        let find = |policy: MeshPolicy, p: [usize; 3], patch: clipping::Patch<'_>| {
            // Like areas and volumes, retain lattice data through the cell
            // checks. A round trip through SI can lose the separation from
            // a facet when the world origin is far from the mesh.
            let wall = CutCellWall {
                cell: grid.cell_unchecked(p),
                centroid_m: patch.center,
                area_vector_m2: patch.area,
                covariance: patch.covariance,
            };
            let mut mark = Cell::default();
            if patch.beyond.is_none() {
                mark.record(policy, p, &patch);
            }
            (p, patch.beyond, wall, mark)
        };
        type Found = ([usize; 3], Option<Axis>, CutCellWall, Cell);
        let mut emit = |(p, beyond, wall, mark): Found| {
            let (center, area) = (wall.centroid_m, wall.area_vector_m2);
            if let Some(axis) = beyond {
                // Start value of this column for the solid that crosses its
                // low end. It is not a wall of the tank's fluid.
                let d = axis.index();
                fields.areas[d][grid.face_unchecked(axis, p)] += area[d];
                return Ok(());
            }
            let i = wall.cell;
            budget.push(&mut fields.walls, wall)?;
            cells[i].merge(mark);
            for axis in Axis::ALL {
                let d = axis.index();
                let mut high = p;
                high[d] += 1;
                fields.areas[d][grid.face_unchecked(axis, high)] += area[d];
                fields.volumes[i] += area[d] * (center[d] - (p[d] as f64 + 0.5));
            }
            Ok(())
        };
        let (volume, centroid) = if fields.bodies.is_empty() {
            let mesh = &fields.source;
            let find = |p, patch: clipping::Patch<'_>| find(mesh.policy(), p, patch);
            match spanning_axis {
                Some(axis) => prism::integrate(mesh, grid, &scale, axis, |p, v| emit(find(p, v))),
                None => {
                    let domain = clipping::Domain {
                        counts: grid.counts(),
                        crossed: exterior.crossed,
                    };
                    let (signed, center) = clipping::integrate(mesh, &scale, domain, find, emit)?;
                    fields.fragment_source.set_orientation(signed.signum());
                    Ok((signed.abs(), center))
                }
            }?
        } else {
            let domain = clipping::Domain {
                counts: grid.counts(),
                crossed: exterior.crossed,
            };
            sets::rasterize(&mut fields.bodies, &scale, domain, find, emit)?
        };
        fields.solid_centroid_m = scale.world(centroid);
        fields.solid_volume_m3 = volume * grid.cell_volume();
        if !fields.solid_volume_m3.is_normal() {
            return Err(CutCellError::InsufficientPrecision);
        }
        let witness_peak = fields.finish(&scale, &cells, volume, &mut budget)?;
        for body in &fields.bodies {
            body.check_volume(grid, &fields.volumes)?;
        }
        let pair_peak = if spanning_axis.is_some() {
            fields.index_prism_pairs(&mut budget)?
        } else {
            0
        };
        fields.check_connectivity(&mut cells, &mut budget)?;
        fields.construction_bytes = budget
            .used
            .max(validation_bytes)
            .max(pair_peak)
            .max(witness_peak);
        Ok(Self(Arc::new(fields)))
    }

    /// Indexed triangles in metres for column and visibility queries. For a
    /// collection this is a uniformly outward-wound two-sided surface. Use
    /// [Self::body_source] for the original per-body policies and winding.
    pub fn source_mesh(&self) -> &CollisionMesh {
        &self.0.source
    }

    /// Candidate facets of the source shell projecting on a cell
    /// along one axis. Use the same lattice snapping as rasterization.
    pub(crate) fn visit_column(
        &self,
        cell: [usize; 3],
        axis: usize,
        mut visit: impl FnMut([[f64; 3]; 3]),
    ) -> Result<(), CutCellError> {
        let scale = Scale::new(self.geometry())?;
        let lower = cell.map(|i| i as f64);
        let mut lo = scale.world(lower);
        let mut hi = scale.world(lower.map(|v| v + 1.));
        let (first, last) = self.source_mesh().bounds();
        lo[axis] = self.geometry().origin()[axis].min(first[axis]);
        hi[axis] = self.geometry().upper()[axis].max(last[axis]);
        self.source_mesh().visit_box(lo, hi, |triangle| {
            visit(triangle.map(|v| {
                let p = scale.lattice(v);
                array::from_fn(|d| p[d] - lower[d])
            }));
        });
        Ok(())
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
    /// Indices of the fully dry cells in ascending order.
    pub(crate) fn dry_indices(&self) -> &[u32] {
        &self.0.dry
    }
    /// Retained vector capacities. Count this payload once across clones.
    pub fn allocated_bytes(&self) -> usize {
        (self.0.volumes.capacity() + self.0.areas.iter().map(Vec::capacity).sum::<usize>())
            * size_of::<f64>()
            + self.0.walls.capacity() * size_of::<CutCellWall>()
            + self.0.prism_pairs.capacity() * size_of::<[u32; 2]>()
            + self.0.dry.capacity() * size_of::<u32>()
            + self.0.source.allocated_bytes()
            + sets::allocated(&self.0.bodies)
            + self.0.fragment_source.allocated_bytes()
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

/// Smallest volume of fluid or solid in a voxel that both share, as a
/// fraction of the voxel. The checks of the total volume allow for it.
pub(crate) const SLIVER: f64 = 2. * ROUND;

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
    ) -> Result<usize, CutCellError> {
        let grid = &self.grid;
        let convex =
            self.source.policy() == MeshPolicy::ConvexSolid || self.fragment_source.is_prism();
        let ids = if convex {
            Vec::new()
        } else {
            witness_index(&self.walls, cells, budget)?
        };
        let owner = |&id: &u32| self.walls[id as usize].cell;
        let mut groups = ids.chunk_by(|a, b| owner(a) == owner(b));
        let mut integral = Sum::default();
        let mut row = [0; 3];
        let mut faces = [0; 3];
        // A column starts fully open. Projected wall area is the jump in
        // open area across each cell. March in X-fast order, so the low face
        // is already integrated in all three directions.
        let [nx, ny, _] = grid.counts();
        for (i, cell) in cells.iter().enumerate() {
            let x = i % nx;
            if x == 0 {
                row = [0, i / nx % ny, i / (nx * ny)];
                faces = Axis::ALL.map(|axis| grid.face_unchecked(axis, row));
            }
            let p = [x, row[1], row[2]];
            if self.spanning_axis.is_none()
                && cell.untouched()
                && self.volumes[i] == 0.0
                && open_untouched(
                    &mut self.areas,
                    p,
                    faces.map(|first| first + x),
                    [1, nx, nx * ny],
                )
            {
                self.volumes[i] = grid.cell_volume();
                continue;
            }
            let convex = convex || cell.interior == Some(MeshPolicy::ConvexSolid);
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
                    areas[lo] = aperture(1.0 + areas[lo])?;
                }
                areas[hi] = aperture(areas[lo] + areas[hi])?;
                if next[d] == grid.counts()[d] && areas[hi] != 1.0 && !self.exterior.crossed[d][1] {
                    return Err(CutCellError::InsufficientPrecision);
                }
                if cell.interior.is_some() && convex {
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
            let mut fraction = if let Some(axis) = self.spanning_axis {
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
            if cell.interior.is_some() {
                // A point strictly on the fluid side of every local facet
                // can see every fluid point. A ray from it cannot leave
                // solid again, so it certifies one connected fluid region.
                let connected = if convex {
                    cell.connected()
                } else {
                    cell.excluded != u8::MAX
                        || groups.next().is_some_and(|group| {
                            owner(&group[0]) == i && wet_witness(&self.walls, group, p)
                        })
                };
                if fraction == 0.0 || fraction == 1.0 {
                    // A wall enters this voxel, but the fluid or the solid
                    // on one side of it is too small to measure. While a
                    // body turns slowly this can last for many steps. Keep
                    // the smallest volume, provided the fluid has a way out.
                    let open = Axis::ALL.into_iter().any(|axis| {
                        let d = axis.index();
                        let mut next = p;
                        next[d] += 1;
                        [p, next]
                            .into_iter()
                            .any(|q| self.areas[d][grid.face_unchecked(axis, q)] > 0.0)
                    });
                    if !open || self.spanning_axis.is_some() {
                        return Err(CutCellError::UnresolvedCell { cell: i });
                    }
                    fraction = fraction.clamp(SLIVER, 1.0 - SLIVER);
                } else if !connected {
                    self.fragment_source
                        .partition(i, p, &self.source, scale, budget)?;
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
        // The mesh does not know how much of it lies inside the tank.
        let whole = self.exterior.crossed == Crossed::default();
        if integral.value() < 0.0
            || whole
                && (integral.value() == 0.0
                    || (integral.value() - reference_volume).abs()
                        > 16.0 * ROUND * reference_volume.max(1.0))
        {
            return Err(CutCellError::InsufficientPrecision);
        }
        for w in &mut self.walls {
            w.convert_to_si(scale)?;
        }
        for (area, scale) in self.areas.iter_mut().zip(scale.face) {
            crate::parallel::try_for_each_chunk_mut(
                area,
                crate::observation::CalculationStage::FieldUpdate,
                2048,
                |_, area| {
                    for value in area {
                        let m2 = *value * scale;
                        if *value > 0.0 && !m2.is_normal() {
                            return Err(CutCellError::InsufficientPrecision);
                        }
                        *value = m2;
                    }
                    Ok(())
                },
            )?;
        }
        let peak = budget.used;
        budget.used -= ids.capacity() * size_of::<u32>();
        Ok(peak)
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
        crate::parallel::try_for_each_chunk_mut(
            cells,
            crate::observation::CalculationStage::FieldUpdate,
            2048,
            |start, cells| {
                crate::parallel::for_each_row_mut(cells, start, counts, |_, [x, y, z], cells| {
                    for (i, cell) in cells.iter_mut().enumerate() {
                        let p = [x + i, y, z];
                        cell.ways = 0;
                        for (d, axis) in Axis::ALL.into_iter().enumerate() {
                            let mut above = p;
                            above[d] += 1;
                            let open = |q| self.areas[d][grid.face_unchecked(axis, q)] != 0.0;
                            let low = p[d] > 0 && open(p);
                            let high = above[d] < counts[d] && open(above);
                            cell.ways |= (u8::from(low) | u8::from(high) << 1) << (2 * d);
                        }
                    }
                    Ok::<_, CutCellError>(())
                })
            },
        )?;
        // The fluid is one region, or every region reaches an outlet.
        let outlets = self.exterior.outlets;
        let divided = outlets != Crossed::default();
        for (i, &volume) in self.volumes.iter().enumerate() {
            let source = if divided {
                let p = coordinate(counts, i);
                (0..3).any(|d| {
                    (outlets[d][0] && p[d] == 0) || (outlets[d][1] && p[d] + 1 == counts[d])
                })
            } else {
                queue.is_empty()
            };
            if volume > 0.0 && source {
                queue.push(i as u32);
                cells[i].visited = true;
            }
        }
        let strides = [1, counts[0], counts[0] * counts[1]];
        let mut head = 0;
        while head < queue.len() {
            let i = queue[head] as usize;
            head += 1;
            let ways = cells[i].ways;
            for (d, stride) in strides.into_iter().enumerate() {
                for (positive, j) in [(0, i.wrapping_sub(stride)), (1, i + stride)] {
                    if ways >> (2 * d + positive) & 1 == 0 || cells[j].visited {
                        continue;
                    }
                    if self.volumes[j] == 0.0 {
                        return Err(CutCellError::InsufficientPrecision);
                    }
                    cells[j].visited = true;
                    queue.push(j as u32);
                }
            }
        }
        if queue.len() != wet {
            return Err(CutCellError::DisconnectedFluid);
        }
        Ok(())
    }
}

/// Open the faces of voxel `p` if no wall changes them and its `low` ones are
/// open, or return false. The voxel is then all fluid, as the general way finds.
#[inline(always)]
fn open_untouched(
    areas: &mut [Vec<f64>; 3],
    p: [usize; 3],
    low: [usize; 3],
    steps: [usize; 3],
) -> bool {
    // The first face of a column still holds its change from open.
    let untouched = (0..3).all(|d| {
        let open = if p[d] == 0 { 0.0 } else { 1.0 };
        areas[d][low[d]] == open && areas[d][low[d] + steps[d]] == 0.0
    });
    if untouched {
        for d in 0..3 {
            areas[d][low[d]] = 1.0;
            areas[d][low[d] + steps[d]] = 1.0;
        }
    }
    untouched
}

// Index just the cells without a shared wet corner, preserving the original
// order of quadrature both globally and inside each local certificate.
fn witness_index(
    walls: &[CutCellWall],
    cells: &[Cell],
    budget: &mut Budget,
) -> Result<Vec<u32>, CutCellError> {
    let mut ids = Vec::new();
    for (id, wall) in walls.iter().enumerate() {
        if cells[wall.cell].excluded == u8::MAX
            && cells[wall.cell].interior != Some(MeshPolicy::ConvexSolid)
        {
            budget.push(
                &mut ids,
                u32::try_from(id).map_err(|_| CutCellError::CapacityOverflow)?,
            )?;
        }
    }
    ids.sort_unstable_by_key(|&id| (walls[id as usize].cell, id));
    Ok(ids)
}

struct WetPlane {
    center: [f64; 3],
    area: [f64; 3],
    scale: f64,
}

impl WetPlane {
    fn new(p: [usize; 3], center: [f64; 3], area: [f64; 3]) -> Self {
        Self {
            center: array::from_fn(|d| center[d] - p[d] as f64),
            area,
            scale: area.iter().map(|v| v.abs()).sum(),
        }
    }

    fn signed(&self, q: [f64; 3]) -> f64 {
        (0..3).map(|d| (q[d] - self.center[d]) * self.area[d]).sum()
    }

    fn strictly_wet(&self, q: [f64; 3]) -> bool {
        let distance = self.signed(q);
        distance.is_finite() && distance > ROUND * self.scale
    }

    // Project onto the wet half-space inside the inset cell. If a component
    // reaches a cell face, keep it there and close the remaining distance
    // along the other axes. This resolves planes nearly parallel to a face
    // without an arbitrarily long sequence of projection and clipping.
    fn project(&self, q: &mut [f64; 3], margin: f64) {
        let mut n = self.area.map(|a| a / self.scale);
        for _ in 0..3 {
            let gap = margin - self.signed(*q) / self.scale;
            let norm = n.iter().map(|v| v * v).sum::<f64>();
            if gap <= 0. || !norm.is_normal() {
                return;
            }
            let shift = gap / norm;
            let mut pinned = false;
            for (x, dir) in q.iter_mut().zip(&mut n) {
                let next = *x + shift * *dir;
                if !(margin..=1. - margin).contains(&next) {
                    *x = next.clamp(margin, 1. - margin);
                    *dir = 0.;
                    pinned = true;
                }
            }
            if !pinned {
                *q = array::from_fn(|d| q[d] + shift * n[d]);
                return;
            }
        }
    }
}

// Near an oblique vertex the common wet half-spaces may intersect the
// cube only between corners. Cyclic projections propose a point inside
// that intersection, with extra clearance to absorb rounding. Certify
// the final point independently against every plane using the same
// strict inequality as for corners. Convergence is never assumed.
fn wet_witness(walls: &[CutCellWall], ids: &[u32], p: [usize; 3]) -> bool {
    const MARGIN: f64 = 4. * ROUND;
    if ids.is_empty() {
        return false;
    }
    let planes = || {
        ids.iter().map(|&id| {
            let w = &walls[id as usize];
            WetPlane::new(p, w.centroid_m, w.area_vector_m2)
        })
    };
    let mut q = [0.5; 3];
    for _ in 0..64 {
        for plane in planes() {
            if !plane.scale.is_normal() {
                return false;
            }
            plane.project(&mut q, MARGIN);
        }
        if q.iter().all(|&v| (MARGIN..=1. - MARGIN).contains(&v))
            && planes().all(|plane| plane.strictly_wet(q))
        {
            return true;
        }
    }
    false
}

// Each fluid point outside a convex solid can reach a corner in a separating
// half-space. Link corners along uncut cube edges to certify that one pressure
// unknown cannot bridge two disconnected fluid pockets.
#[derive(Clone, Copy, Default)]
struct Cell {
    wet: u8,
    excluded: u8,
    crossed: u16,
    interior: Option<MeshPolicy>,
    visited: bool,
    /// Open faces inside the grid, a low and a high bit for each axis.
    ways: u8,
}

impl Cell {
    /// Whether no wall enters the voxel.
    fn untouched(&self) -> bool {
        self.interior.is_none() && self.wet == 0
    }

    /// Add the marks of a later patch.
    fn merge(&mut self, later: Self) {
        self.wet |= later.wet;
        self.excluded |= later.excluded;
        self.crossed |= later.crossed;
        self.interior = later.interior.or(self.interior);
    }

    fn record(&mut self, policy: MeshPolicy, p: [usize; 3], patch: &clipping::Patch<'_>) {
        let local = |v: [f64; 3]| -> [f64; 3] { array::from_fn(|d| v[d] - p[d] as f64) };
        let plane = WetPlane::new(p, patch.center, patch.area);
        for corner in 0..8 {
            if plane.strictly_wet(array::from_fn(|d| f64::from((corner >> d) & 1))) {
                self.wet |= 1 << corner;
            } else if !patch.aligned {
                self.excluded |= 1 << corner;
            }
        }
        if !patch.aligned {
            self.interior = Some(policy);
        }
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

#[cfg(test)]
mod witness_tests {
    use super::*;

    fn wall(cell: usize, x: f64, area: f64) -> CutCellWall {
        CutCellWall {
            cell,
            centroid_m: [x, 0.5, 0.5],
            area_vector_m2: [area, 0., 0.],
            covariance: [0.; 6],
        }
    }

    #[test]
    fn a_nearly_grid_parallel_plane_has_a_narrow_visible_interval() {
        let mut first = wall(0, 0., 1.);
        first.centroid_m = [1. - 1e-5, 0.9, 0.5];
        first.area_vector_m2 = [1., 1e-4, 0.];
        let mut second = wall(0, 0., 1.);
        second.area_vector_m2 = [0., -1., 0.];
        // At the right face, the first plane demands y > 0.8.
        second.centroid_m[1] = 0.9;
        assert!(wet_witness(&[first, second], &[0, 1], [0; 3]));
        second.centroid_m[1] = 0.8;
        assert!(!wet_witness(&[first, second], &[0, 1], [0; 3]));
    }

    #[test]
    fn wet_side_requires_strict_separation_even_for_tiny_facets() {
        let accepts = |lo, hi| {
            let walls = [wall(0, lo, 1e-180), wall(0, hi, -0.5)];
            wet_witness(&walls, &[0, 1], [0; 3])
        };
        assert!(accepts(0.2, 0.2 + 32. * ROUND));
        assert!(!accepts(0.2, 0.2 + ROUND));
        assert!(!accepts(0.2, 0.2));
        assert!(!accepts(0.3, 0.2));
        assert!(!accepts(f64::NAN, 0.2));
        assert!(!accepts(-0.1, 0.));
        assert!(!wet_witness(&[], &[], [0; 3]));
    }

    #[test]
    fn only_missing_corner_proofs_require_bounded_scratch() {
        let mut cells = [Cell::default(); 3];
        let walls = [
            wall(2, 2.4, 1.),
            wall(0, 0.5, 1.),
            wall(1, 1.4, 1.),
            wall(2, 2.7, -1.),
        ];
        let mut budget = Budget { used: 0, limit: 0 };
        assert!(
            witness_index(&walls, &cells, &mut budget)
                .unwrap()
                .is_empty()
        );
        cells[1].excluded = u8::MAX;
        cells[2].excluded = u8::MAX;
        let Err(CutCellError::BufferLimit { required, .. }) =
            witness_index(&walls, &cells, &mut budget)
        else {
            panic!("missing witness memory check")
        };
        budget.limit = required;
        let ids = witness_index(&walls, &cells, &mut budget).unwrap();
        assert_eq!(ids, [2, 0, 3]);
        assert_eq!(budget.used, ids.capacity() * size_of::<u32>());
    }

    fn box_shell(lo: [f64; 3], hi: [f64; 3]) -> (Vec<[f64; 3]>, Vec<[usize; 3]>) {
        let vertices = (0..8)
            .map(|i| array::from_fn(|d| if i & (1 << d) == 0 { lo[d] } else { hi[d] }))
            .collect();
        let mut triangles = Vec::new();
        for d in 0..3 {
            let a = 1 << ((d + 1) % 3);
            let b = 1 << ((d + 2) % 3);
            let h = 1 << d;
            triangles.extend([[0, b, a + b], [0, a + b, a], [h, h + a, 7], [h, 7, h + b]]);
        }
        (vertices, triangles)
    }

    fn clip(
        vertices: Vec<[f64; 3]>,
        triangles: Vec<[usize; 3]>,
    ) -> Result<CutCellGeometry, CutCellError> {
        let mesh = CollisionMesh::new(vertices, triangles, MeshPolicy::TwoSidedSurface).unwrap();
        let grid = GridGeometry::new([8; 3], [0.125; 3], [0.; 3]).unwrap();
        CutCellGeometry::from_closed_mesh(&grid, &mesh, 1 << 20)
    }

    #[test]
    fn separate_fluid_pockets_across_a_subcell_sheet_remain_unresolved() {
        for width in [0.06, 2_f64.powi(-20)] {
            // The sheet spans full cells in y and z. Fluid can flow around
            // it globally, but not across it inside the individual cells.
            let (v, mut t) = box_shell([0.28, 0.25, 0.25], [0.28 + width, 0.75, 0.75]);
            for _ in 0..2 {
                assert_eq!(
                    clip(v.clone(), t.clone()),
                    Err(CutCellError::UnresolvedCell {
                        cell: 2 + 2 * 8 + 2 * 64
                    })
                );
                for face in &mut t {
                    face.swap(0, 1);
                }
            }
        }
    }

    #[test]
    fn a_sliver_below_rounding_keeps_the_smallest_volume() {
        // Each voxel next to this wall has 1e-13 of its volume in the fluid.
        // Its neighbor sees an open face, so it cannot be dry.
        let (v, t) = box_shell([0.25 + 1e-14, 0.25, 0.25], [0.75; 3]);
        let cut = clip(v, t).unwrap();
        let cell = 2 + 3 * 8 + 3 * 64;
        let full = 0.125_f64.powi(3);
        assert_eq!(cut.fluid_volumes()[cell], SLIVER * full);
        assert_eq!(cut.fluid_volumes()[cell - 1], full);
        assert_eq!(cut.fluid_volumes()[cell + 1], 0.);
        // The wall has sixteen of these voxels.
        let error = cut.fluid_volumes().iter().sum::<f64>() - (1. - 0.125);
        assert!(error.abs() < 17. * SLIVER * full, "{error:e}");
    }

    #[test]
    fn disconnected_inner_shell_cannot_create_a_closed_pocket() {
        let (mut outer, mut faces) = box_shell([0.25; 3], [0.75; 3]);
        let (inner, reversed) = box_shell([0.375; 3], [0.625; 3]);
        faces.extend(reversed.into_iter().map(|[a, b, c]| [a + 8, c + 8, b + 8]));
        outer.extend(inner);
        assert_eq!(clip(outer, faces), Err(CutCellError::InvalidShell));
    }
}
