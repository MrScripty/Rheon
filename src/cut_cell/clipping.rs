//! Convex polygon clipping in lattice units. Every triangle is split into X
//! slabs, Y strips, then Z cells. Only intersected ranges are visited.
use super::{Crossed, CutCellError, Scale, Sum, grid_incident};
use crate::{Axis, CollisionMesh};
use std::array;

type Point = [f64; 3];
type Result<T> = std::result::Result<T, CutCellError>;

// Each of the six bounding half-spaces can add at most one vertex to a
// convex triangle. No allocation in the clipping loop.
const MAX_VERTICES: usize = 3 + 6;
pub(super) const MAX_CLIPPED_PARTS: usize = 8_000_000;

pub(super) struct Patch<'a> {
    pub points: &'a [Point],
    pub center: Point,
    pub area: Point,
    pub covariance: [f64; 6],
    pub aligned: bool,
    /// Set if the patch lies outside of the low end of this axis. The cell
    /// is then the first one of the column that the patch projects on.
    pub beyond: Option<Axis>,
}

#[derive(Clone, Copy)]
pub(super) struct Domain {
    pub counts: [usize; 3],
    pub crossed: Crossed,
}

fn sub(a: Point, b: Point) -> Point {
    array::from_fn(|d| a[d] - b[d])
}
fn cross(a: Point, b: Point) -> Point {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn dot(a: Point, b: Point) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub(super) fn integrate(
    mesh: &CollisionMesh,
    scale: &Scale,
    domain: Domain,
    emit: impl FnMut([usize; 3], Patch<'_>) -> Result<()>,
) -> Result<(f64, Point)> {
    let (signed, center) = measure(mesh, scale)?;
    let mut work = MAX_CLIPPED_PARTS;
    rasterize(mesh, scale, domain, signed < 0., &mut work, emit)?;
    // The caller also needs the winding to clip temporary fluid controls.
    Ok((signed, center))
}

pub(super) fn measure(mesh: &CollisionMesh, scale: &Scale) -> Result<(f64, Point)> {
    // Sum signed tetrahedra about a nearby reference. For a reentrant
    // boundary the reference can lie outside or on a facet. Winding is
    // a property of the entire connected shell, never of one tetrahedron.
    let mut total = [Sum::default(); 3];
    for &p in mesh.vertices() {
        for (acc, v) in total.iter_mut().zip(scale.lattice(p)) {
            acc.add(v);
        }
    }
    let reference = total.map(|s| s.value() / mesh.vertices().len() as f64);
    let mut volume = Sum::default();
    let mut moment = [Sum::default(); 3];
    let mut magnitude = Sum::default();
    let points = |t: &[usize; 3]| t.map(|i| scale.lattice(mesh.vertices()[i]));
    for triangle in mesh.triangles() {
        let [a, b, c] = points(triangle);
        let v = dot(cross(sub(b, a), sub(c, a)), sub(a, reference)) / 6.;
        magnitude.add(v.abs());
        volume.add(v);
        for d in 0..3 {
            moment[d].add(v * 0.25 * (reference[d] + a[d] + b[d] + c[d]));
        }
    }
    let signed = volume.value();
    if !signed.is_normal() || signed.abs() <= super::ROUND * magnitude.value() {
        return Err(CutCellError::InsufficientPrecision);
    }
    Ok((signed, moment.map(|s| s.value() / signed)))
}

pub(super) fn rasterize(
    mesh: &CollisionMesh,
    scale: &Scale,
    domain: Domain,
    reversed: bool,
    work: &mut usize,
    mut emit: impl FnMut([usize; 3], Patch<'_>) -> Result<()>,
) -> Result<()> {
    let points = |t: &[usize; 3]| t.map(|i| scale.lattice(mesh.vertices()[i]));
    for triangle in mesh.triangles() {
        let [a, mut b, mut c] = points(triangle);
        let n = cross(sub(b, a), sub(c, a));
        if reversed {
            std::mem::swap(&mut b, &mut c);
        }
        let mut poly = Polygon::new();
        for p in [a, b, c] {
            poly.push(p)?;
        }
        let normal = if reversed { n.map(|v| -v) } else { n };
        let place = Place {
            cell: [0; 3],
            beyond: None,
        };
        poly.split(0, place, normal, &domain, work, &mut emit)?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Place {
    cell: [usize; 3],
    beyond: Option<Axis>,
}

#[derive(Clone, Copy)]
struct Polygon {
    points: [Point; MAX_VERTICES],
    len: usize,
}

impl Polygon {
    fn new() -> Self {
        Self {
            points: [[0.0; 3]; MAX_VERTICES],
            len: 0,
        }
    }
    fn points(&self) -> &[Point] {
        &self.points[..self.len]
    }
    fn push(&mut self, point: Point) -> Result<()> {
        if self.len > 0 && (self.points[self.len - 1] == point || self.points[0] == point) {
            return Ok(());
        }
        if self.len == MAX_VERTICES {
            return Err(CutCellError::InsufficientPrecision);
        }
        self.points[self.len] = point;
        self.len += 1;
        Ok(())
    }

    fn clip(&self, d: usize, plane: f64, keep_above: bool) -> Result<Self> {
        let mut out = Self::new();
        let mut a = self.points[self.len - 1];
        for &b in self.points() {
            if (a[d] < plane && b[d] > plane) || (a[d] > plane && b[d] < plane) {
                // Evaluate a shared edge in canonical order, interpolating
                // from the nearest endpoint to limit cancellation.
                let (u, v) = if (plane - a[d]).abs() < (plane - b[d]).abs()
                    || ((plane - a[d]).abs() == (plane - b[d]).abs() && a[d] < b[d])
                {
                    (a, b)
                } else {
                    (b, a)
                };
                let t = (plane - u[d]) / (v[d] - u[d]);
                out.push(array::from_fn(|k| {
                    if k == d {
                        plane
                    } else {
                        grid_incident(u[k] + t * (v[k] - u[k]))
                    }
                }))?;
            }
            if b[d] == plane || (b[d] > plane) == keep_above {
                out.push(b)?;
            }
            a = b;
        }
        Ok(out)
    }

    fn split(
        &self,
        d: usize,
        mut place: Place,
        normal: Point,
        domain: &Domain,
        work: &mut usize,
        emit: &mut impl FnMut([usize; 3], Patch<'_>) -> Result<()>,
    ) -> Result<()> {
        let mut low = self.points[0][d];
        let mut high = low;
        for p in self.points() {
            low = low.min(p[d]);
            high = high.max(p[d]);
        }
        let mut begin = low.floor() as i64;
        let mut end = high.ceil() as i64;
        if begin == end {
            // Nonzero area on an integer plane belongs to the wet side.
            if normal[d] < 0.0 {
                begin -= 1;
            } else {
                end += 1;
            }
        }
        if begin < 0 && domain.crossed[d][0] && place.beyond.is_none() {
            *work = work
                .checked_sub(1)
                .ok_or(CutCellError::RasterizationLimit)?;
            let mut piece = *self;
            if high > 0. {
                piece = piece.clip(d, 0., false)?;
            }
            let place = Place {
                beyond: Some(Axis::ALL[d]),
                ..place
            };
            piece.descend(d, place, normal, domain, work, emit)?;
        }
        for k in begin.max(0) as usize..end.clamp(0, domain.counts[d] as i64) as usize {
            *work = work
                .checked_sub(1)
                .ok_or(CutCellError::RasterizationLimit)?;
            let mut piece = *self;
            if low < k as f64 {
                piece = piece.clip(d, k as f64, true)?;
            }
            if piece.len >= 3 && high > (k + 1) as f64 {
                piece = piece.clip(d, (k + 1) as f64, false)?;
            }
            place.cell[d] = k;
            piece.descend(d, place, normal, domain, work, emit)?;
        }
        Ok(())
    }

    fn descend(
        &self,
        d: usize,
        place: Place,
        normal: Point,
        domain: &Domain,
        work: &mut usize,
        emit: &mut impl FnMut([usize; 3], Patch<'_>) -> Result<()>,
    ) -> Result<()> {
        if self.len < 3 {
            return Ok(());
        }
        if d < 2 {
            return self.split(d + 1, place, normal, domain, work, emit);
        }
        if let Some(mut patch) = self.measure(normal)? {
            patch.beyond = place.beyond;
            emit(place.cell, patch)?;
        }
        Ok(())
    }

    fn measure(&self, normal: Point) -> Result<Option<Patch<'_>>> {
        // Use the largest projection to weight the fan. Retain the original
        // triangle's plane for the direction of every fragment.
        let mut d = 0;
        for k in 1..3 {
            if normal[k].abs() > normal[d].abs() {
                d = k;
            }
        }
        let a = self.points[0];
        let mut twice_area = 0.0;
        let mut moment = [0.0; 3];
        for edge in self.points()[1..].windows(2) {
            let b = sub(edge[0], a);
            let c = sub(edge[1], a);
            let weight = cross(b, c)[d];
            twice_area += weight;
            for k in 0..3 {
                moment[k] += weight * (b[k] + c[k]);
            }
        }
        if twice_area == 0.0 {
            return Ok(None);
        }
        if twice_area * normal[d] <= 0.0 {
            return Err(CutCellError::InsufficientPrecision);
        }
        let center = array::from_fn(|k| a[k] + moment[k] / (3.0 * twice_area));
        let area = normal.map(|n| 0.5 * twice_area * (n / normal[d]));
        // In triangle barycentric coordinates the area means of λ_i² and
        // λ_i λ_j (i ≠ j) are 1/6 and 1/12 respectively. Sum about the
        // final centroid to avoid subtracting large raw second moments.
        let mut covariance = [0.0; 6];
        let u = sub(a, center);
        for edge in self.points()[1..].windows(2) {
            let weight = cross(sub(edge[0], a), sub(edge[1], a))[d] / (12.0 * twice_area);
            let v = sub(edge[0], center);
            let w = sub(edge[1], center);
            let sum: Point = array::from_fn(|i| u[i] + v[i] + w[i]);
            for (entry, (i, j)) in covariance.iter_mut().zip(super::UPPER) {
                *entry += weight * (sum[i] * sum[j] + u[i] * u[j] + v[i] * v[j] + w[i] * w[j]);
            }
        }
        let aligned =
            (0..3).any(|k| a[k].fract() == 0.0 && self.points().iter().all(|v| v[k] == a[k]));
        Ok(Some(Patch {
            points: self.points(),
            center,
            area,
            covariance,
            aligned,
            beyond: None,
        }))
    }
}
