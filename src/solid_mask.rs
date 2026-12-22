//! Full-cell solids for the two-material MAC grid.
use crate::voxel_material::{MAX_VOXEL_AXIS_CELLS, supports_counts};
use crate::{Axis, CollisionMesh, GridGeometry, MeshPolicy, SolidBox};
use std::{fmt, sync::Arc};

/// Admits 1,000 triangles where a body covers every row of a 1000³ grid.
const MAX_MESH_PLANE_TESTS: usize = 2_000_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SolidMaskError {
    UnsupportedGrid,
    NonConvexMesh,
    MeshOutsideDomain,
    RasterizationLimit,
    AllocationFailed,
    PackedLength,
    PackedPadding,
    Empty,
    InvalidCell([usize; 3]),
    DuplicateCell([usize; 3]),
}

impl fmt::Display for SolidMaskError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedGrid => {
                write!(
                    f,
                    "solid masks require 4–{MAX_VOXEL_AXIS_CELLS} cells per axis"
                )
            }
            Self::NonConvexMesh => f.write_str("voxelization requires a validated convex solid"),
            Self::MeshOutsideDomain => f.write_str("the solid mesh must fit inside the domain"),
            Self::RasterizationLimit => {
                f.write_str("solid mesh and grid exceed the voxelization work limit")
            }
            Self::AllocationFailed => f.write_str("could not allocate solid occupancy"),
            Self::PackedLength => f.write_str("packed occupancy length does not match the grid"),
            Self::PackedPadding => f.write_str("packed occupancy has nonzero padding bits"),
            Self::Empty => f.write_str("the solid occupies no cell centres"),
            Self::InvalidCell(cell) => {
                write!(f, "solid cell {cell:?} is outside the interior grid")
            }
            Self::DuplicateCell(cell) => write!(f, "solid cell {cell:?} is listed twice"),
        }
    }
}

impl std::error::Error for SolidMaskError {}

/// Immutable occupied-cell geometry tied to one exact lattice. Clones share
/// the occupancy. The outer cell layer is fluid.
#[derive(Debug, Clone, PartialEq)]
pub struct SolidMask {
    grid: GridGeometry,
    words: Arc<Vec<u64>>,
    count: usize,
    index_sum: [usize; 3],
}

impl SolidMask {
    /// Little-endian bits, one per cell in x-fast order, with zero padding.
    pub fn packed_bytes(&self) -> Result<Vec<u8>, SolidMaskError> {
        let len = self.grid.cell_len().div_ceil(8);
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(len)
            .map_err(|_| SolidMaskError::AllocationFailed)?;
        bytes.extend(self.words.iter().flat_map(|w| w.to_le_bytes()).take(len));
        Ok(bytes)
    }

    pub fn from_packed_bytes(grid: &GridGeometry, bytes: &[u8]) -> Result<Self, SolidMaskError> {
        let cells = grid.cell_len();
        if bytes.len() != cells.div_ceil(8) {
            return Err(SolidMaskError::PackedLength);
        }
        let tail = cells % 8;
        if tail != 0 && bytes[bytes.len() - 1] >> tail != 0 {
            return Err(SolidMaskError::PackedPadding);
        }
        Self::from_cells(
            grid,
            (0..cells)
                .filter(|&i| bytes[i / 8] & (1 << (i % 8)) != 0)
                .map(|i| cell_coordinate(grid, i)),
        )
    }

    pub fn from_cells(
        grid: &GridGeometry,
        cells: impl IntoIterator<Item = [usize; 3]>,
    ) -> Result<Self, SolidMaskError> {
        let counts = grid.counts();
        if !supports_counts(grid) {
            return Err(SolidMaskError::UnsupportedGrid);
        }
        let mut words = Vec::new();
        let n = grid.cell_len().div_ceil(64);
        words
            .try_reserve_exact(n)
            .map_err(|_| SolidMaskError::AllocationFailed)?;
        words.resize(n, 0);
        let mut count = 0;
        let mut index_sum = [0; 3];
        for cell in cells {
            if (0..3).any(|d| cell[d] == 0 || cell[d] >= counts[d] - 1) {
                return Err(SolidMaskError::InvalidCell(cell));
            }
            let i = grid.cell_unchecked(cell);
            let bit = 1_u64 << (i % 64);
            let word = &mut words[i / 64];
            if *word & bit != 0 {
                return Err(SolidMaskError::DuplicateCell(cell));
            }
            *word |= bit;
            count += 1;
            for d in 0..3 {
                index_sum[d] += cell[d];
            }
        }
        if count == 0 {
            return Err(SolidMaskError::Empty);
        }
        Ok(Self {
            grid: grid.clone(),
            words: Arc::new(words),
            count,
            index_sum,
        })
    }

    /// Occupy each cell whose centre is inside or on the admitted mesh, using
    /// the contact tolerance of the convex shell. The mesh is borrowed only
    /// during sampling. The work bound is `rows * (nx + triangles)` half-space
    /// tests, capped at 2 billion. Only X rows within one cell of the mesh
    /// bounds count.
    pub fn from_convex_mesh(
        grid: &GridGeometry,
        mesh: &CollisionMesh,
    ) -> Result<Self, SolidMaskError> {
        if mesh.policy() != MeshPolicy::ConvexSolid {
            return Err(SolidMaskError::NonConvexMesh);
        }
        if !supports_counts(grid) {
            return Err(SolidMaskError::UnsupportedGrid);
        }
        let (lo, hi) = mesh.bounds();
        let origin = grid.origin();
        let spacing = grid.spacing();
        let counts = grid.counts();
        if (0..3).any(|d| lo[d] <= origin[d] || hi[d] >= grid.upper()[d]) {
            return Err(SolidMaskError::MeshOutsideDomain);
        }
        let nx = counts[0];
        // One extra row on each side exceeds the contact tolerance.
        let rows = |d: usize| {
            let index = |x: f64| ((x - origin[d]) / spacing[d]) as usize;
            index(lo[d]).saturating_sub(1)..(index(hi[d]) + 2).min(counts[d])
        };
        let (ys, zs) = (rows(1), rows(2));
        // Each failed plane test removes one centre from the row permanently.
        // Each plane contributes at most one successful test to that row.
        if (ys.len() * zs.len()).saturating_mul(nx + mesh.triangles().len()) > MAX_MESH_PLANE_TESTS
        {
            return Err(SolidMaskError::RasterizationLimit);
        }
        let center = |d: usize, i: usize| origin[d] + (i as f64 + 0.5) * spacing[d];
        let mut xs = [0.0; MAX_VOXEL_AXIS_CELLS];
        for (x, value) in xs[..nx].iter_mut().enumerate() {
            *value = center(0, x);
        }
        let rows = zs.flat_map(|z| ys.clone().map(move |y| (y, z)));
        Self::from_cells(
            grid,
            rows.flat_map(|(y, z)| {
                mesh.convex_x_span(&xs[..nx], center(1, y), center(2, z))
                    .map(move |x| [x, y, z])
            }),
        )
    }

    pub fn geometry(&self) -> &GridGeometry {
        &self.grid
    }

    pub fn occupied_count(&self) -> usize {
        self.count
    }

    pub fn contains_cell(&self, cell: [usize; 3]) -> bool {
        self.grid
            .cell_index(cell)
            .is_some_and(|i| self.contains_index(i))
    }

    pub fn cells(&self) -> impl Iterator<Item = [usize; 3]> + '_ {
        (0..self.grid.cell_len())
            .filter(|&i| self.contains_index(i))
            .map(|i| cell_coordinate(&self.grid, i))
    }

    pub fn center(&self) -> [f64; 3] {
        std::array::from_fn(|d| {
            self.grid.origin()[d]
                + (self.index_sum[d] as f64 / self.count as f64 + 0.5) * self.grid.spacing()[d]
        })
    }

    /// Occupancy array payload shared by every clone.
    pub fn allocated_bytes(&self) -> usize {
        size_of::<u64>() * self.words.capacity()
    }

    /// Each exposed face, with the side relative to the solid.
    pub fn boundary_faces(&self) -> impl Iterator<Item = (Axis, [usize; 3], bool)> + '_ {
        self.cells().flat_map(move |cell| {
            Axis::ALL.into_iter().flat_map(move |axis| {
                let d = axis.index();
                [false, true].into_iter().filter_map(move |high| {
                    let mut fluid = cell;
                    fluid[d] = if high { cell[d] + 1 } else { cell[d] - 1 };
                    let mut face = cell;
                    face[d] += usize::from(high);
                    (!self.contains_cell(fluid)).then_some((axis, face, high))
                })
            })
        })
    }

    fn contains_index(&self, i: usize) -> bool {
        self.words[i / 64] & (1_u64 << (i % 64)) != 0
    }

    fn blocks_face(&self, axis: Axis, face: [usize; 3]) -> bool {
        let d = axis.index();
        let mut below = face;
        below[d] = below[d].saturating_sub(1);
        self.contains_cell(face) || self.contains_cell(below)
    }
}

fn cell_coordinate(grid: &GridGeometry, cell: usize) -> [usize; 3] {
    let [nx, ny, _] = grid.counts();
    [cell % nx, cell / nx % ny, cell / (nx * ny)]
}

#[derive(Clone)]
pub(crate) enum OccupiedSolid {
    Box(SolidBox),
    FloorBlock(SolidBox),
    Mask(SolidMask),
    // Attached at X− and Y−, extruded through periodic Z. Unlike an
    // immersed mask, only the two positive X/Y panels are wetted.
    Step([usize; 3]),
    Cut(crate::CutCellGeometry),
}

#[derive(Clone, Copy)]
pub(crate) enum SolidView<'a> {
    Box(SolidBox),
    FloorBlock(SolidBox),
    Mask(&'a SolidMask),
    Step([usize; 3]),
    Cut(&'a crate::CutCellGeometry),
}

impl OccupiedSolid {
    pub(crate) fn step_fits(
        [x, y, z]: [usize; 3],
        grid: &GridGeometry,
        periodic: [bool; 3],
    ) -> bool {
        let [nx, ny, nz] = grid.counts();
        periodic == [false, false, true] && (1..nx).contains(&x) && (1..ny).contains(&y) && z == nz
    }

    pub(crate) fn view(&self) -> SolidView<'_> {
        match self {
            Self::Box(solid) => SolidView::Box(*solid),
            Self::FloorBlock(solid) => SolidView::FloorBlock(*solid),
            Self::Mask(solid) => SolidView::Mask(solid),
            Self::Step(hi) => SolidView::Step(*hi),
            Self::Cut(solid) => SolidView::Cut(solid),
        }
    }
}

fn step_cells([x, y, z]: [usize; 3]) -> impl Iterator<Item = [usize; 3]> {
    (0..z).flat_map(move |k| (0..y).flat_map(move |j| (0..x).map(move |i| [i, j, k])))
}

impl SolidView<'_> {
    pub(crate) fn contains_cell(self, cell: [usize; 3]) -> bool {
        match self {
            Self::Box(solid) | Self::FloorBlock(solid) => solid.contains_cell(cell),
            Self::Mask(solid) => solid.contains_cell(cell),
            Self::Step(hi) => (0..3).all(|d| cell[d] < hi[d]),
            Self::Cut(solid) => solid
                .geometry()
                .cell_index(cell)
                .is_some_and(|i| solid.fluid_volumes()[i] == 0.0),
        }
    }

    pub(crate) fn contains_index(self, grid: &GridGeometry, index: usize) -> bool {
        match self {
            Self::Box(solid) | Self::FloorBlock(solid) => {
                solid.contains_cell(cell_coordinate(grid, index))
            }
            Self::Mask(solid) => solid.contains_index(index),
            Self::Step(_) => self.contains_cell(cell_coordinate(grid, index)),
            Self::Cut(solid) => solid.fluid_volumes()[index] == 0.0,
        }
    }

    pub(crate) fn blocks_face(self, axis: Axis, face: [usize; 3]) -> bool {
        match self {
            Self::Box(solid) | Self::FloorBlock(solid) => solid.blocks_face(axis, face),
            Self::Mask(solid) => solid.blocks_face(axis, face),
            Self::Step(hi) => (0..3).all(|d| face[d] < hi[d] + usize::from(d == axis.index())),
            Self::Cut(solid) => {
                solid.open_areas(axis)[solid.geometry().face_unchecked(axis, face)] == 0.0
            }
        }
    }

    pub(crate) fn center(self, grid: &GridGeometry) -> [f64; 3] {
        match self {
            Self::Box(solid) | Self::FloorBlock(solid) => solid.center(grid),
            Self::Mask(solid) => solid.center(),
            Self::Step(hi) => {
                std::array::from_fn(|d| grid.origin()[d] + 0.5 * hi[d] as f64 * grid.spacing()[d])
            }
            Self::Cut(solid) => solid.solid_centroid_m(),
        }
    }

    pub(crate) fn for_each_cell(self, visit: impl FnMut([usize; 3])) {
        match self {
            Self::Box(solid) | Self::FloorBlock(solid) => solid.cells().for_each(visit),
            Self::Mask(solid) => solid.cells().for_each(visit),
            Self::Step(hi) => step_cells(hi).for_each(visit),
            Self::Cut(solid) => solid.dry_cells().for_each(visit),
        }
    }

    pub(crate) fn for_each_blocked_face(self, axis: Axis, mut visit: impl FnMut([usize; 3])) {
        match self {
            Self::Box(solid) | Self::FloorBlock(solid) => solid.blocked_faces(axis).for_each(visit),
            Self::Step(mut hi) => {
                hi[axis.index()] += 1;
                step_cells(hi).for_each(visit);
            }
            Self::Cut(solid) => {
                let [nx, ny, _] = solid.geometry().face_counts(axis);
                for (i, &area) in solid.open_areas(axis).iter().enumerate() {
                    if area == 0.0 {
                        visit([i % nx, i / nx % ny, i / (nx * ny)]);
                    }
                }
            }
            Self::Mask(solid) => {
                for mut p in solid.cells() {
                    visit(p);
                    p[axis.index()] += 1;
                    visit(p);
                }
            }
        }
    }

    pub(crate) fn panels<E>(
        self,
        mut visit: impl FnMut(Axis, bool, [usize; 3], [usize; 3]) -> Result<(), E>,
    ) -> Result<(), E> {
        match self {
            Self::Box(solid) => solid.panels(false, visit),
            Self::FloorBlock(solid) => solid.panels(true, visit),
            Self::Step([lip, height, span]) => {
                for z in 0..span {
                    for j in 0..height {
                        let p = [lip, j, z];
                        visit(Axis::X, true, p, p)?;
                    }
                    for i in 0..lip {
                        let p = [i, height, z];
                        visit(Axis::Y, true, p, p)?;
                    }
                }
                Ok(())
            }
            Self::Cut(_) => unreachable!("embedded walls require cut-cell quadrature"),
            Self::Mask(solid) => {
                for (axis, face, high) in solid.boundary_faces() {
                    let mut fluid = face;
                    fluid[axis.index()] -= usize::from(!high);
                    visit(axis, high, face, fluid)?;
                }
                Ok(())
            }
        }
    }
}
