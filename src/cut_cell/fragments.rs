//! Sparse controls for closed shells and upright rectangular solids. The
//! layout fixes the physical control boundaries over one interval. A
//! divider embedded entirely in solid can follow the same pair of walls.
mod assemble;
mod clip;
mod connectivity;
mod fill;
mod integral;
mod layout;
mod outlet;
mod piece;
mod polygon;
mod prism;
mod shell;
mod time;

pub(crate) use time::{ApertureSweep, SweptAperture};

use super::{
    Budget, Crossed, CutCellError as Error, CutCellGeometry, Exterior, MAX_PARTS, ROUND, Scale,
};
use crate::{Axis, CollisionMesh, GridGeometry};
use layout::{Partition, Separator};
use polygon::{Polygon, horizontal};
use prism::Rectangle;

type Point = [f64; 3];
type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Bounds {
    lo: Point,
    hi: Point,
}

impl Bounds {
    /// An artificial divider must keep the same position after adding
    /// any admissible voxel index. Adjacent patches otherwise acquire
    /// sliver windows that disappear in the sweep's lattice coordinates.
    /// Only subdivision proposals are quantized, before certification.
    fn cut_position(x: f64) -> f64 {
        let extent = crate::geometry::MAX_GRID_EDGE as f64;
        (extent + x) - extent
    }

    const CELL: Self = Self {
        lo: [0.; 3],
        hi: [1.; 3],
    };

    fn section(self) -> Polygon {
        Polygon::rectangle(horizontal(self.lo), horizontal(self.hi))
    }

    fn restrict(&mut self, axis: Axis, offset: f64, part: usize) {
        let d = axis.index();
        if part == 0 {
            self.hi[d] = self.hi[d].min(offset);
        } else {
            self.lo[d] = self.lo[d].max(offset);
        }
    }
}

#[derive(Debug, PartialEq, Clone, Copy)]
struct Split {
    cell: usize,
    axis: Axis,
    gap: [f64; 2],
    sides: [u8; 2],
}

#[derive(Debug, PartialEq, Clone, Copy)]
enum Shape {
    Prism(Rectangle),
    Shell { orientation: f64 },
}

#[derive(Debug, PartialEq)]
pub(super) struct Source {
    shape: Shape,
    // Strict meshes may use temporary interval controls while still
    // requiring a single connected fluid region at each accepted pose.
    persistent: bool,
    splits: Vec<Division>,
}

#[derive(Debug, PartialEq)]
struct Division {
    cell: usize,
    /// A strip of solid spanning the whole voxel permits a single cut.
    /// Other geometries need a common subdivision of the supplied poses.
    strip: Option<Split>,
}

impl Source {
    pub(super) fn strict() -> Self {
        Self {
            persistent: false,
            ..Self::outward_shell()
        }
    }

    pub(super) fn set_orientation(&mut self, sign: f64) {
        if let Shape::Shell { orientation } = &mut self.shape {
            *orientation = sign;
        }
    }

    pub(super) fn outward_shell() -> Self {
        Self {
            shape: Shape::Shell { orientation: 1. },
            persistent: true,
            splits: Vec::new(),
        }
    }

    pub(super) fn is_prism(&self) -> bool {
        matches!(self.shape, Shape::Prism(_))
    }

    fn rectangle(&self) -> Result<Rectangle> {
        match self.shape {
            Shape::Prism(rectangle) => Ok(rectangle),
            Shape::Shell { .. } => Err(Error::InvalidShell),
        }
    }

    pub(super) fn partition(
        &mut self,
        cell: usize,
        p: [usize; 3],
        mesh: &CollisionMesh,
        scale: &Scale,
        budget: &mut Budget,
    ) -> Result<()> {
        if !self.persistent {
            return Err(Error::UnresolvedCell { cell });
        }
        let local = self.local(mesh, scale, p)?;
        let strip = match local.classify(cell) {
            Ok(None) => return Ok(()),
            Ok(Some(split)) => Some(split),
            Err(Error::UnresolvedCell { .. }) if !self.is_prism() => None,
            Err(err) => return Err(err),
        };
        budget.push(&mut self.splits, Division { cell, strip })
    }
    pub(super) fn allocated_bytes(&self) -> usize {
        self.splits.capacity() * size_of::<Division>()
    }
    fn find(&self, cell: usize) -> Option<&Division> {
        self.splits
            .binary_search_by_key(&cell, |s| s.cell)
            .ok()
            .map(|i| &self.splits[i])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FragmentOwner {
    pub cell: usize,
    /// Local control index. Ordinary cells always use part zero.
    pub part: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FragmentCell {
    pub cell: usize,
    // Faces emitted by this cell are consecutive. The lower of two
    // partitioned owners is responsible for their shared face.
    face_start: usize,
    pub parts: usize,
    pub volume_m3: [f64; MAX_PARTS],
    pub centroid_m: [Point; MAX_PARTS],
    /// True when this pose requires separate controls even without motion.
    pub is_split: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FragmentFace {
    pub axis: Axis,
    pub face: usize,
    pub low: FragmentOwner,
    pub high: FragmentOwner,
    /// Boxes of the two partitions that meet here. A pocket made of
    /// several boxes can own more than one patch of the same face.
    boxes: [u8; 2],
    pub area_m2: f64,
    pub centroid_m: Point,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FragmentLink {
    pub cell: usize,
    /// The normal points from the first control to the second.
    pub parts: [usize; 2],
    boxes: [u8; 2],
    pub axis: Axis,
    pub distance_m: f64,
    pub area_m2: f64,
    pub centroid_m: Point,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FragmentWall {
    pub owner: FragmentOwner,
    pub centroid_m: Point,
    /// Outward from the solid.
    pub area_vector_m2: Point,
}

impl FragmentWall {
    /// Single-point quadrature for tangential shear. Only the resultant
    /// at the centroid is used. Affine pressure needs its own second moments.
    pub(crate) fn shear_point(self) -> super::CutCellWall {
        super::CutCellWall {
            cell: self.owner.cell,
            centroid_m: self.centroid_m,
            area_vector_m2: self.area_vector_m2,
            covariance: [0.; 6],
        }
    }
}

#[derive(Debug, PartialEq)]
pub(crate) struct FragmentLayout {
    grid: GridGeometry,
    cuts: Vec<Separator>,
    adaptive: Vec<Partition>,
}

pub(crate) struct Patch {
    pub axis: Axis,
    pub p: [usize; 3],
    pub at: f64,
    pub lo: Point,
    pub hi: Point,
}

#[derive(Debug, PartialEq)]
pub(crate) struct FragmentGeometry {
    grid: GridGeometry,
    cut: CutCellGeometry,
    partitions: Vec<Partition>,
    cells: Vec<FragmentCell>,
    faces: Vec<FragmentFace>,
    links: Vec<FragmentLink>,
    walls: Vec<FragmentWall>,
}

impl CutCellGeometry {
    /// True even at a pose without disconnected cells. Opt-in cuts may
    /// require positive cap clearances smaller than one grid spacing.
    pub(crate) fn is_fragmented(&self) -> bool {
        self.fragments().persistent
    }
    /// Outer walls that the solid may cross.
    pub(crate) fn crossed(&self) -> Crossed {
        self.0.exterior.crossed
    }
    pub(crate) fn exterior(&self) -> Exterior {
        self.0.exterior
    }
    pub(crate) fn is_fragmented_shell(&self) -> bool {
        self.is_fragmented() && !self.fragments().is_prism()
    }
    pub(crate) fn has_split_cells(&self) -> bool {
        !self.fragments().splits.is_empty()
    }
    pub(crate) fn split_count(&self) -> usize {
        self.fragments().splits.len()
    }
    pub(crate) fn has_split_cell(&self, cell: usize) -> bool {
        self.fragments().find(cell).is_some()
    }
    fn fragments(&self) -> &Source {
        &self.0.fragment_source
    }
    pub(crate) fn from_fragmented_prism(
        grid: &GridGeometry,
        mesh: &CollisionMesh,
        limit: usize,
    ) -> Result<Self> {
        let rectangle = Rectangle::detect(mesh, &Scale::new(grid)?)?;
        let source = Source {
            shape: Shape::Prism(rectangle),
            persistent: true,
            splits: Vec::new(),
        };
        Self::build(grid, mesh, None, Some(source), Exterior::default(), limit)
    }
    pub(crate) fn from_fragmented_shell(
        grid: &GridGeometry,
        mesh: &CollisionMesh,
        exterior: Exterior,
        limit: usize,
    ) -> Result<Self> {
        let source = Source::outward_shell();
        Self::build(grid, mesh, None, Some(source), exterior, limit)
    }
}

impl FragmentGeometry {
    pub(crate) fn same_planes(&self, other: &Self) -> bool {
        self.partitions == other.partitions
    }
    pub(crate) fn is_shell(&self) -> bool {
        !self.cut.fragments().is_prism()
    }
    pub(crate) fn cut(&self) -> &CutCellGeometry {
        &self.cut
    }
    pub(crate) fn matches_pose(&self, cut: &CutCellGeometry) -> bool {
        &self.cut == cut
    }
    pub(crate) fn geometry(&self) -> &GridGeometry {
        &self.grid
    }
    /// Sorted by ascending X-fast cell index.
    pub(crate) fn cells(&self) -> &[FragmentCell] {
        &self.cells
    }
    pub(crate) fn faces(&self) -> &[FragmentFace] {
        &self.faces
    }
    /// The patches emitted by the owner of this Cartesian
    /// face. Its neighboring partition may have changed between layouts.
    pub(crate) fn face_candidates(&self, f: &FragmentFace) -> std::ops::Range<usize> {
        self.face_owners(f.low.cell, f.high.cell)
    }
    /// Candidate patches for the face between two adjacent cells. Check
    /// both endpoints within the range since the owner emits other faces.
    pub(crate) fn face_owners(&self, low: usize, high: usize) -> std::ops::Range<usize> {
        let owner = [low, high]
            .into_iter()
            .find_map(|cell| self.cells.binary_search_by_key(&cell, |c| c.cell).ok());
        match owner {
            None => 0..0,
            Some(i) => {
                self.cells[i].face_start
                    ..self
                        .cells
                        .get(i + 1)
                        .map_or(self.faces.len(), |c| c.face_start)
            }
        }
    }
    pub(crate) fn links(&self) -> &[FragmentLink] {
        &self.links
    }
    pub(crate) fn walls(&self) -> &[FragmentWall] {
        &self.walls
    }
    pub(crate) fn allocated_bytes(&self) -> usize {
        self.cells.capacity() * size_of::<FragmentCell>()
            + self.partitions.capacity() * size_of::<Partition>()
            + self.faces.capacity() * size_of::<FragmentFace>()
            + self.links.capacity() * size_of::<FragmentLink>()
            + self.walls.capacity() * size_of::<FragmentWall>()
    }

    /// Volume on the n · x ≤ offset side of a plane in world coordinates.
    pub(crate) fn plane_volume_m3(
        &self,
        cell: usize,
        part: usize,
        normal: Point,
        offset_m: f64,
    ) -> Result<f64> {
        self.clip_volume_m3(cell, part, normal, offset_m, None)
    }
}

#[cfg(test)]
mod tests;
