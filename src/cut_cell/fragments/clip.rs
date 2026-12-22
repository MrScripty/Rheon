//! Intersect a wet part with an arbitrary PLIC plane and an optional
//! coordinate-aligned sweep slab. Decompose each clipped triangular prism
//! into three equal-volume tetrahedra. Signed values at vertices suffice
//! even for a plane almost parallel to a coordinate axis.
use super::{
    Axis, Bounds, Error, FragmentGeometry, FragmentOwner, Point, ROUND, Result, Scale, Shape,
    layout::Partition, piece::Piece, shell::Shell,
};
use crate::cut_cell::{Sum, coordinate};
use std::array;

impl FragmentGeometry {
    /// An outlet split across receiving controls needs one phase trace
    /// per subface. This includes T-junctions inside the same voxel.
    pub(crate) fn divided_outlet(&self, index: usize, high: bool) -> Result<bool> {
        let side = usize::from(!high);
        let (id, donor, axis) = if let Some(face) = self.faces.get(index) {
            let owner = if high { face.low } else { face.high };
            let i = self
                .cells
                .binary_search_by_key(&owner.cell, |c| c.cell)
                .ok();
            (i, usize::from(face.boxes[side]), face.axis)
        } else {
            let link = self
                .links
                .get(index - self.faces.len())
                .ok_or(Error::UnsupportedGrid)?;
            let i = self.cells.binary_search_by_key(&link.cell, |c| c.cell).ok();
            (
                i,
                usize::from(link.boxes[side]),
                self.fixed_patch(index)?.axis,
            )
        };
        let bounds = id.map_or(Bounds::CELL, |i| self.partitions[i].boxes[donor]);
        let window = self.fixed_patch(index)?;
        Ok((0..3).any(|d| {
            d != axis.index() && (window.lo[d] > bounds.lo[d] || window.hi[d] < bounds.hi[d])
        }))
    }

    pub(crate) fn patch_area_m2(&self, index: usize) -> Result<f64> {
        if let Some(face) = self.faces.get(index) {
            return Ok(face.area_m2);
        }
        self.links
            .get(index - self.faces.len())
            .map(|link| link.area_m2)
            .ok_or(Error::UnsupportedGrid)
    }

    /// Phase integrals in m² over this open patch and unit time, with
    /// weights 1−t and t. PLIC coordinates are local to the donor.
    /// Positions on a partially blocked shared face must be tested against
    /// the actual triangle mask, including an aligned leading edge.
    pub(crate) fn aperture_phase_moments_m2(
        &self,
        index: usize,
        high: bool,
        normal: Point,
        offset: f64,
        travel: Point,
    ) -> Result<[f64; 2]> {
        let area = self.patch_area_m2(index)?;
        if area == 0. {
            return Ok([0.; 2]);
        }
        let window = self.fixed_patch(index)?;
        let (p, at) = if let Some(face) = self.faces.get(index) {
            let owner = if high { face.low } else { face.high };
            (coordinate(self.grid.counts(), owner.cell), f64::from(high))
        } else {
            (window.p, window.at)
        };
        let scale = Scale::new(&self.grid)?;
        let mesh = self.cut.source_mesh();
        let shell = match self.cut.fragments().shape {
            Shape::Prism(_) => Shell::new(mesh, &scale)?,
            Shape::Shell { orientation } => Shell::with_orientation(mesh, &scale, orientation)?,
        };
        let bounds = Bounds {
            lo: window.lo,
            hi: window.hi,
        };
        let values = shell.local(p)?.aperture_time_moments(
            bounds,
            window.axis,
            at,
            normal,
            offset,
            travel,
        )?;
        let full = scale.face[window.axis.index()];
        let areas = values.map(|v| v * full);
        let bound = 0.5 * area;
        if areas
            .iter()
            .any(|&area| !area.is_finite() || area < 0. || area > bound + 16. * ROUND * full)
        {
            return Err(Error::InsufficientPrecision);
        }
        Ok(areas.map(|area| area.min(bound)))
    }

    /// Intersect the wet part with two half-spaces n · x ≤ offset in
    /// metres. The optional second normal has one nonzero component.
    pub(crate) fn clip_volume_m3(
        &self,
        cell: usize,
        part: usize,
        normal: Point,
        offset_m: f64,
        second: Option<(Point, f64)>,
    ) -> Result<f64> {
        let owner = FragmentOwner { cell, part };
        self.pocket(owner, (normal, offset_m), second)
    }

    /// Wet volume and its portion below one plane, for either a fragment
    /// or an ordinary neighboring cell seen across an open subface.
    pub(crate) fn sample_plane_volume_m3(
        &self,
        owner: FragmentOwner,
        normal: Point,
        offset_m: f64,
    ) -> Result<(f64, f64)> {
        let cell = owner.cell;
        let plane = (normal, offset_m);
        if owner.part == 0 && self.cells.binary_search_by_key(&cell, |c| c.cell).is_err() {
            let wet = *self
                .cut
                .fluid_volumes()
                .get(cell)
                .ok_or(Error::UnresolvedCell { cell })?;
            return Ok((
                wet,
                self.intersection(cell, Bounds::CELL, wet, plane, None)?,
            ));
        }
        let (_, volume) = self.control(owner)?;
        Ok((volume, self.pocket(owner, plane, None)?))
    }

    // Add the boxes of a pocket. Their total cannot exceed its volume.
    fn pocket(
        &self,
        owner: FragmentOwner,
        plane: (Point, f64),
        second: Option<(Point, f64)>,
    ) -> Result<f64> {
        let (partition, volume) = self.control(owner)?;
        let mut total = 0.;
        for bounds in partition.members(owner.part) {
            total += self.intersection(owner.cell, bounds, volume, plane, second)?;
        }
        if total > volume + 16. * ROUND * self.grid.cell_volume() {
            return Err(Error::InsufficientPrecision);
        }
        Ok(total.min(volume))
    }

    fn control(&self, owner: FragmentOwner) -> Result<(&Partition, f64)> {
        let FragmentOwner { cell, part } = owner;
        let i = self
            .cells
            .binary_search_by_key(&cell, |c| c.cell)
            .map_err(|_| Error::UnresolvedCell { cell })?;
        if part >= self.cells[i].parts {
            return Err(Error::UnresolvedCell { cell });
        }
        Ok((&self.partitions[i], self.cells[i].volume_m3[part]))
    }

    pub(crate) fn same_partition(&self, row: usize, other: &Self, other_row: usize) -> bool {
        self.partitions[row] == other.partitions[other_row]
    }

    /// Intersect two subdivisions of the same accepted geometry. No
    /// flux is implied by a change of artificial control boundaries.
    pub(crate) fn overlap_m3(
        &self,
        owner: FragmentOwner,
        other: &Self,
        part: usize,
        plane: Option<(Point, f64)>,
    ) -> Result<f64> {
        let cell = owner.cell;
        let (own, v) = self.control(owner)?;
        let (theirs, w) = other.control(FragmentOwner { cell, part })?;
        if v == 0. || w == 0. {
            return Ok(0.);
        }
        let limit = v.min(w);
        let round = 16. * ROUND * self.grid.cell_volume();
        let p = coordinate(self.grid.counts(), cell);
        let scale = Scale::new(&self.grid)?;
        let piece = self
            .cut
            .fragments()
            .local(self.cut.source_mesh(), &scale, p)?;
        let mut total = 0.;
        for a in own.members(owner.part) {
            for b in theirs.members(part) {
                let shared = Bounds {
                    lo: array::from_fn(|d| a.lo[d].max(b.lo[d])),
                    hi: array::from_fn(|d| a.hi[d].min(b.hi[d])),
                };
                if (0..3).any(|d| shared.lo[d] >= shared.hi[d]) {
                    continue;
                }
                total += if let Some(plane) = plane {
                    self.intersection(cell, shared, limit, plane, None)?
                } else {
                    piece.volume(shared)?.value * self.grid.cell_volume()
                };
            }
        }
        if !(0.0..=limit + round).contains(&total) {
            return Err(Error::InsufficientPrecision);
        }
        Ok(total.min(limit))
    }

    /// True wet overlap between two Cartesian patches on the same face.
    pub(crate) fn overlap_m2(&self, index: usize, other: &Self, j: usize) -> Result<f64> {
        let a = self.fixed_patch(index)?;
        let b = other.fixed_patch(j)?;
        if a.axis != b.axis || a.p != b.p {
            return Err(Error::UnsupportedGrid);
        }
        let mut bounds = Bounds { lo: a.lo, hi: a.hi };
        if !bounds.intersect_face(Bounds { lo: b.lo, hi: b.hi }, a.axis) {
            return Ok(0.);
        }
        let scale = Scale::new(&self.grid)?;
        let piece = self
            .cut
            .fragments()
            .local(self.cut.source_mesh(), &scale, a.p)?;
        Ok(piece.aperture(bounds, a.axis, 0.)?.value * scale.face[a.axis.index()])
    }

    fn intersection(
        &self,
        cell: usize,
        mut bounds: Bounds,
        volume: f64,
        (normal, offset_m): (Point, f64),
        second: Option<(Point, f64)>,
    ) -> Result<f64> {
        let p = coordinate(self.grid.counts(), cell);
        let h = self.grid.spacing();
        let origin = array::from_fn(|d| self.grid.origin()[d] + h[d] * p[d] as f64);
        let plane = Plane::local(normal, offset_m, origin, h)?;
        if let Some((n, k)) = second {
            let slab = Plane::local(n, k, origin, h)?;
            let mut axes = Axis::ALL.into_iter().filter(|a| slab.n[a.index()] != 0.);
            let axis = axes.next().ok_or(Error::InsufficientPrecision)?;
            if axes.next().is_some() {
                return Err(Error::InsufficientPrecision);
            }
            let a = slab.n[axis.index()];
            bounds.restrict(axis, slab.k / a, usize::from(a < 0.));
        }
        if volume == 0. || (0..3).any(|d| bounds.hi[d] <= bounds.lo[d]) {
            return Ok(0.);
        }
        let mut total = Sum::default();
        let scale = Scale::new(&self.grid)?;
        match self
            .cut
            .fragments()
            .local(self.cut.source_mesh(), &scale, p)?
        {
            Piece::Shell(section) => total.add(section.clip_volume(bounds, plane.n, plane.k)?),
            Piece::Prism(column) => column.prisms(bounds, |poly, a, b| {
                poly.triangles(|tri, area| {
                    let at = |y| tri.map(|[x, z]| plane.signed([x, y, z]));
                    let [l, m, n] = at(a);
                    let [u, v, w] = at(b);
                    let fraction = (tetrahedron([l, m, n, u])
                        + tetrahedron([m, n, u, v])
                        + tetrahedron([n, u, v, w]))
                        / 3.;
                    total.add(fraction * area * (b - a));
                })
            })?,
        }
        let clipped = total.value() * self.grid.cell_volume();
        if !clipped.is_finite()
            || clipped < 0.
            || clipped > volume + 16. * ROUND * self.grid.cell_volume()
        {
            return Err(Error::InsufficientPrecision);
        }
        Ok(clipped.min(volume))
    }
}

struct Plane {
    n: Point,
    k: f64,
}

impl Plane {
    fn local(n: Point, k: f64, origin: Point, h: Point) -> Result<Self> {
        let scale = n.into_iter().map(f64::abs).fold(0f64, f64::max);
        if !scale.is_normal() || n.iter().any(|x| !x.is_finite()) || !k.is_finite() {
            return Err(Error::InsufficientPrecision);
        }
        let mut signed = Sum::default();
        signed.add(k / scale);
        let n = array::from_fn(|d| {
            let unit = n[d] / scale;
            signed.add(-unit * origin[d]);
            unit * h[d]
        });
        let k = signed.value();
        let size = n.into_iter().map(f64::abs).fold(k.abs(), f64::max);
        if !size.is_normal() || !k.is_finite() || n == [0.; 3] {
            return Err(Error::InsufficientPrecision);
        }
        Ok(Self {
            n: n.map(|x| x / size),
            k: k / size,
        })
    }

    fn signed(&self, p: Point) -> f64 {
        self.k - (0..3).map(|d| self.n[d] * p[d]).sum::<f64>()
    }
}

/// Positive vertices lie inside. For two inside vertices the clipped
/// polyhedron has six vertices. Its three tetrahedra have volumes pq,
/// qr(1-p), rs(1-q), relative to the uncut tetrahedron.
pub(super) fn tetrahedron(values: [f64; 4]) -> f64 {
    let mut a = [0.; 4];
    let mut n = 0;
    let mut i = 4;
    for x in values {
        if x >= 0. {
            a[n] = x;
            n += 1;
        } else {
            i -= 1;
            a[i] = x;
        }
    }
    let edge = |l: usize, h: usize| a[l] / (a[l] - a[h]);
    match n {
        0 => 0.,
        1 => edge(0, 1) * edge(0, 2) * edge(0, 3),
        2 => {
            let (p, q, r, s) = (edge(0, 2), edge(0, 3), edge(1, 2), edge(1, 3));
            p * q + q * r * (1. - p) + r * s * (1. - q)
        }
        3 => {
            let (p, q, r) = (edge(0, 3), edge(1, 3), edge(2, 3));
            p + (1. - p) * (q + (1. - q) * r)
        }
        _ => 1.,
    }
}
