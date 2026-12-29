//! One shared grid for separated, independently admitted solid shells.
//! Retain compact per-body sources for future poses and one outward-wound
//! BVH for column integrals and wall visibility. A gap wider than a cell
//! excludes two distinct bodies touching the same cut cell or aperture.
//! One solid may surround another, like a housing and its rotor.
mod cells;
mod cover;
use super::{
    Axis, Budget, CollisionMesh, CutCellError as Error, CutCellGeometry, Exterior, GridGeometry,
    MAX_CUT_BODIES, MeshPolicy, ROUND, Scale, Sum, clipping, closed, coordinate, supports_counts,
};
use crate::mesh_collision::MeshCollisionError;
pub(super) use cells::Cells;
pub(super) use cover::Cover;
use std::array;

type Point = [f64; 3];
type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Bounds {
    pub lo: Point,
    pub hi: Point,
}

impl Bounds {
    // Include both the world-to-lattice round trip near grid planes and
    // endpoint matching error in the swept vertex interpolation.
    pub fn padded(mut self, scale: &Scale) -> Self {
        for d in 0..3 {
            let magnitude =
                scale.origin[d].abs() / scale.h[d] + self.lo[d].abs().max(self.hi[d].abs());
            let margin = 32. * ROUND + 4. * f64::EPSILON * magnitude;
            self.lo[d] -= margin;
            self.hi[d] += margin;
        }
        self
    }

    pub fn separate(self, other: Self) -> bool {
        (0..3).any(|d| self.lo[d] - other.hi[d] > 1. || other.lo[d] - self.hi[d] > 1.)
    }

    pub fn covers(self, p: [usize; 3], face: Option<Axis>) -> bool {
        (0..3).all(|d| {
            p[d] as f64 <= self.hi[d]
                && self.lo[d] <= p[d] as f64 + f64::from(face != Some(Axis::ALL[d]))
        })
    }
}

#[derive(Debug, PartialEq)]
pub(super) struct Body {
    mesh: CollisionMesh,
    pub cover: Cover,
    wall_end: usize,
    signed: f64,
    center: Point,
}

impl Body {
    fn crosses(&self, grid: &GridGeometry) -> bool {
        let Bounds { lo, hi } = self.cover.outer;
        (0..3).any(|d| lo[d] < 0. || hi[d] > grid.counts()[d] as f64)
    }

    // Check each body against its own signed tetrahedral volume. A small
    // missing component must not hide in the tolerance of a larger body.
    // The coarse boxes can overlap. Only count a cell for its owner.
    // Nothing is known about the part of a body inside the tank.
    pub(super) fn check_volume(&self, grid: &GridGeometry, volumes: &[f64]) -> Result<()> {
        if self.crosses(grid) {
            return Ok(());
        }
        let lo = self.cover.outer.lo.map(|x| x.floor() as usize);
        let hi = self.cover.outer.hi.map(|x| x.ceil() as usize);
        let mut integral = Sum::default();
        for k in lo[2]..hi[2] {
            for j in lo[1]..hi[1] {
                let start = grid.cell_unchecked([lo[0], j, k]);
                for (i, &v) in volumes[start..start + hi[0] - lo[0]].iter().enumerate() {
                    if v != grid.cell_volume() && self.cover.covers([lo[0] + i, j, k], None) {
                        integral.add(1. - v / grid.cell_volume());
                    }
                }
            }
        }
        let expected = self.signed.abs();
        let actual = integral.value();
        if actual <= 0. || (actual - expected).abs() > 16. * ROUND * expected.max(1.) {
            return Err(Error::InsufficientPrecision);
        }
        Ok(())
    }
}

pub(super) fn allocated(parts: &Vec<Body>) -> usize {
    parts.capacity() * size_of::<Body>()
        + parts
            .iter()
            .map(|b| b.mesh.allocated_bytes() + b.cover.allocated_bytes())
            .sum::<usize>()
}

/// Cells that a solid at rest can touch within `drift` of its position.
pub(super) fn touched(
    mesh: &CollisionMesh,
    scale: &Scale,
    drift: Bounds,
    limit: usize,
) -> Result<Cells> {
    let corner = |i: usize| [scale.lattice(mesh.vertices()[i]), [0.; 3]];
    Cells::new(mesh.triangles().iter().map(|t| t.map(corner)), drift, limit)
}

fn mapped(err: MeshCollisionError) -> Error {
    match err {
        MeshCollisionError::ResourceLimit => Error::RasterizationLimit,
        MeshCollisionError::AllocationFailed => Error::AllocationFailed,
        _ => Error::InsufficientPrecision,
    }
}

impl CutCellGeometry {
    /// Clip one to sixteen closed solids in input order. Each solid must
    /// satisfy [Self::from_closed_mesh]. Every pair of solids must leave
    /// a certified gap wider than one grid cell. One solid may surround
    /// another, like a housing and its rotor. If simple bounds overlap,
    /// at least one cell that neither solid touches must lie between them.
    /// Two cells are enough between faces along the grid. A round gap needs
    /// up to 2.9, and any gap of 3.5 cells passes. Contact is rejected.
    ///
    /// The aggregate is limited to 100,000 vertices and 100,000 triangles.
    /// The byte limit covers managed capacities, including the combined
    /// query geometry, per-body sources and temporary validation arrays.
    pub fn from_closed_bodies(
        grid: &GridGeometry,
        meshes: &[&CollisionMesh],
        limit: usize,
    ) -> Result<Self> {
        Self::body_set(grid, meshes, None, limit)
    }

    pub(crate) fn from_fragmented_bodies(
        grid: &GridGeometry,
        meshes: &[&CollisionMesh],
        exterior: Exterior,
        limit: usize,
    ) -> Result<Self> {
        Self::body_set(grid, meshes, Some(exterior), limit)
    }

    fn body_set(
        grid: &GridGeometry,
        meshes: &[&CollisionMesh],
        split: Option<Exterior>,
        limit: usize,
    ) -> Result<Self> {
        if !supports_counts(grid) {
            return Err(Error::UnsupportedGrid);
        }
        if meshes.len() > MAX_CUT_BODIES {
            return Err(Error::RasterizationLimit);
        }
        if meshes.is_empty() {
            return Err(Error::InvalidShell);
        }
        if let [mesh] = meshes {
            if let Some(exterior) = split {
                return Self::from_fragmented_shell(grid, mesh, exterior, limit);
            }
            return Self::from_closed_mesh(grid, mesh, limit);
        }
        Self::assemble(grid, meshes, &[], split, limit, |_| {
            None::<fn(Point) -> Point>
        })
    }

    /// Rebuild a collection from prescribed rigid transforms. Fixed sources
    /// take the compact copy path and keep what is known about their shape.
    /// Each new mesh is retained directly.
    pub(crate) fn moved_bodies<F>(
        &self,
        limit: usize,
        transform: impl FnMut(usize) -> Option<F>,
    ) -> Result<Self>
    where
        F: Fn(Point) -> Point,
    {
        if self.0.bodies.is_empty() {
            return Err(Error::InvalidShell);
        }
        let mut sources = [self.source_mesh(); MAX_CUT_BODIES];
        for (source, body) in sources.iter_mut().zip(&self.0.bodies) {
            *source = &body.mesh;
        }
        Self::assemble(
            self.geometry(),
            &sources[..self.body_count()],
            &self.0.bodies,
            self.is_fragmented_shell().then(|| self.exterior()),
            limit,
            transform,
        )
    }

    /// `known` is empty or holds each body before its transform.
    fn assemble<F>(
        grid: &GridGeometry,
        meshes: &[&CollisionMesh],
        known: &[Body],
        split: Option<Exterior>,
        limit: usize,
        mut transform: impl FnMut(usize) -> Option<F>,
    ) -> Result<Self>
    where
        F: Fn(Point) -> Point,
    {
        let scale = Scale::new(grid)?;
        let exterior = split.unwrap_or_default();
        let nv = meshes.iter().map(|m| m.vertices().len()).sum::<usize>();
        let nt = meshes.iter().map(|m| m.triangles().len()).sum::<usize>();
        let size = CollisionMesh::surface_bytes(nv, nt).map_err(mapped)?;
        let mut budget = Budget { used: 0, limit };
        let mut checks = closed::Checks::default();
        let mut peak = 0;
        let mut bodies: Vec<Body> = Vec::new();
        budget.reserve(&mut bodies, meshes.len())?;
        for (owner, &source) in meshes.iter().enumerate() {
            let base = budget.used;
            budget.charge(
                base.checked_add(source.compact_bytes())
                    .ok_or(Error::CapacityOverflow)?,
            )?;
            let transform = transform(owner);
            let at_rest = known.get(owner).filter(|_| transform.is_none());
            let mesh = match transform {
                Some(move_point) => source.rigid_copy(move_point),
                None => source.compact_copy(),
            }
            .map_err(mapped)?;
            budget.charge(
                base.checked_add(mesh.allocated_bytes())
                    .ok_or(Error::CapacityOverflow)?,
            )?;
            let (lo, hi) = mesh.bounds();
            let bounds = Bounds {
                lo: scale.lattice(lo),
                hi: scale.lattice(hi),
            };
            if !super::clears(bounds.lo, bounds.hi, grid.counts(), exterior.crossed) {
                return Err(Error::ExteriorClearance);
            }
            let mut cover = match at_rest {
                Some(body) => body.cover.clone(),
                None => Cover::new(&mesh, &scale, bounds),
            };
            let kept = cover.allocated_bytes();
            budget.charge(
                budget
                    .used
                    .checked_add(kept)
                    .ok_or(Error::CapacityOverflow)?,
            )?;
            let margin = cover.margin(bounds);
            let room = limit - budget.used;
            for other in &mut bodies {
                let before = other.cover.allocated_bytes() + cover.allocated_bytes();
                let bounds = other.mesh.bounds();
                let theirs = other.cover.margin(Bounds {
                    lo: scale.lattice(bounds.0),
                    hi: scale.lattice(bounds.1),
                });
                let find = |mesh, margin| touched(mesh, &scale, margin, room);
                Cover::certify(
                    [&mut other.cover, &mut cover],
                    [&|| find(&other.mesh, theirs), &|| find(&mesh, margin)],
                )?;
                let added = other.cover.allocated_bytes() + cover.allocated_bytes() - before;
                budget.charge(budget.used + added)?;
            }
            if mesh.policy() == MeshPolicy::TwoSidedSurface && at_rest.is_none() {
                let retained = budget.used;
                closed::validate_with_work(&mesh, &scale, &mut budget, &mut checks)?;
                peak = peak.max(budget.used);
                budget.used = retained;
            }
            let (signed, center) = match at_rest {
                Some(body) => (body.signed, body.center),
                None => clipping::measure(&mesh, &scale)?,
            };
            if !(signed.abs() * grid.cell_volume()).is_normal() {
                return Err(Error::InsufficientPrecision);
            }
            bodies.push(Body {
                mesh,
                cover,
                wall_end: 0,
                signed,
                center,
            });
        }
        let base = budget.used;
        budget.charge(base.checked_add(size).ok_or(Error::CapacityOverflow)?)?;
        let source = combined_source(&bodies, nv, nt)?;
        budget.charge(
            base.checked_add(source.allocated_bytes())
                .ok_or(Error::CapacityOverflow)?,
        )?;
        let fragments = split.map(|_| super::fragments::Source::outward_shell());
        Self::rasterize(
            grid, source, bodies, None, fragments, exterior, budget, peak,
        )
    }

    /// Number of independently admitted solids. Ordinary single-shell and
    /// periodic constructors produce one body with index zero.
    pub fn body_count(&self) -> usize {
        self.0.bodies.len().max(1)
    }

    /// Original mesh at this pose, preserving its admission policy and winding.
    pub fn body_source(&self, id: usize) -> Option<&CollisionMesh> {
        if self.0.bodies.is_empty() {
            return (id == 0).then_some(self.source_mesh());
        }
        self.0.bodies.get(id).map(|body| &body.mesh)
    }

    /// Solid volume in cubic metres, indexed in constructor order.
    pub fn body_volume_m3(&self, id: usize) -> Option<f64> {
        if self.0.bodies.is_empty() {
            return (id == 0).then_some(self.solid_volume_m3());
        }
        self.0
            .bodies
            .get(id)
            .map(|body| body.signed.abs() * self.geometry().cell_volume())
    }

    /// Solid volume centroid in world coordinates, indexed in constructor order.
    pub fn body_centroid_m(&self, id: usize) -> Option<Point> {
        if self.0.bodies.is_empty() {
            return (id == 0).then_some(self.solid_centroid_m());
        }
        self.0.bodies.get(id).map(|body| {
            array::from_fn(|d| {
                self.geometry().origin()[d] + body.center[d] * self.geometry().spacing()[d]
            })
        })
    }

    /// Owner of a patch indexed into [Self::walls].
    pub fn wall_body(&self, id: usize) -> Option<usize> {
        if id >= self.walls().len() {
            return None;
        }
        Some(self.0.bodies.partition_point(|part| part.wall_end <= id))
    }

    // A broad-phase owner is unambiguous for an affected cell or face.
    // Fully open cells and faces can still lie in a concave body's bounds.
    fn owner(&self, p: [usize; 3], face: Option<Axis>) -> Option<usize> {
        if self.0.bodies.is_empty() {
            return Some(0);
        }
        self.0.bodies.iter().position(|b| b.cover.covers(p, face))
    }

    pub(crate) fn cell_body(&self, cell: usize) -> Option<usize> {
        if cell >= self.geometry().cell_len() {
            return None;
        }
        self.owner(coordinate(self.geometry().counts(), cell), None)
    }

    pub(crate) fn face_body(&self, axis: Axis, face: usize) -> Option<usize> {
        if face >= self.geometry().face_len(axis) {
            return None;
        }
        self.owner(
            coordinate(self.geometry().face_counts(axis), face),
            Some(axis),
        )
    }
}

// Signed integrals along a column can cross several bodies. Give each of
// them the same winding before taking an absolute value of the sum.
fn combined_source(bodies: &[Body], nv: usize, nt: usize) -> Result<CollisionMesh> {
    let mut vertices = Vec::new();
    let mut triangles = Vec::new();
    vertices
        .try_reserve_exact(nv)
        .map_err(|_| Error::AllocationFailed)?;
    triangles
        .try_reserve_exact(nt)
        .map_err(|_| Error::AllocationFailed)?;
    for body in bodies {
        let offset = vertices.len();
        vertices.extend_from_slice(body.mesh.vertices());
        for &triangle in body.mesh.triangles() {
            let mut indices = triangle.map(|i| i + offset);
            if body.signed < 0. {
                indices.swap(1, 2);
            }
            triangles.push(indices);
        }
    }
    CollisionMesh::new(vertices, triangles, MeshPolicy::TwoSidedSurface).map_err(mapped)
}

pub(super) fn rasterize<R: Send>(
    bodies: &mut [Body],
    scale: &Scale,
    domain: clipping::Domain,
    find: impl Fn(MeshPolicy, [usize; 3], clipping::Patch<'_>) -> R + Sync,
    mut emit: impl FnMut(R) -> Result<()>,
) -> Result<(f64, Point)> {
    let mut work = clipping::MAX_CLIPPED_PARTS;
    let mut total = Sum::default();
    let mut center = [Sum::default(); 3];
    let mut end = 0;
    for body in bodies {
        let vol = body.signed.abs();
        total.add(vol);
        for (m, q) in center.iter_mut().zip(body.center) {
            m.add(vol * q);
        }
        let reversed = body.signed < 0.;
        let policy = body.mesh.policy();
        clipping::rasterize(
            &body.mesh,
            scale,
            domain,
            reversed,
            &mut work,
            |p, v| (v.beyond.is_none(), find(policy, p, v)),
            |(inside, found)| {
                end += usize::from(inside);
                emit(found)
            },
        )?;
        body.wall_end = end;
    }
    Ok((total.value(), center.map(|x| x.value() / total.value())))
}
