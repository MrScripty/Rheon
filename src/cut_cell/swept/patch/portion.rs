//! Each endpoint portion borrows the original body's BVH and shares
//! one precomputed travel bound across the two parts of a rotation.
use super::super::raster::Envelope;
use super::{
    Body, Bounds, Column, CutCellGeometry, Invalid, Motion, Point, ROUND, Result, Sum, Triangle,
    Work, array, harmonic,
};
use crate::CollisionMesh;

pub(super) struct Portion<'a> {
    mesh: &'a CollisionMesh,
    shape: [usize; 3],
    path: &'a Motion,
    pub(super) start: f64,
    pub(super) span: f64,
}

pub(super) fn visit(
    [old, next]: [&CutCellGeometry; 2],
    owner: usize,
    path: &Motion,
    mut emit: impl FnMut(Portion<'_>) -> Result<()>,
) -> Result<()> {
    let mut portion = |pose: &CutCellGeometry, path: &Motion, start, span| {
        emit(Portion {
            mesh: pose.body_source(owner).ok_or(Invalid::InvalidShell)?,
            shape: pose.geometry().counts(),
            path,
            start,
            span,
        })
    };
    // Internal planes need not be grid-aligned. For rotation evaluate
    // each half from its nearest endpoint to preserve exact incidents.
    if path.angle == 0. {
        portion(old, path, 0., 1.)
    } else {
        portion(old, &path.portion(old, 0., 0.5)?, 0., 0.5)?;
        portion(next, &path.portion(next, 1., 0.5)?, 1., -0.5)
    }
}

impl Portion<'_> {
    pub(super) fn extend(&self, pad: &mut Point, work: &mut Work<'_>) -> Result<()> {
        // Bound each vertex's travel by the endpoint chord plus M/8
        // for a second-derivative bound M. Convex combinations give the
        // same bound for every point on the initial triangle. Inflate
        // the query into the existing mesh BVH by this much on each side.
        let path = self.path;
        let (s, c) = harmonic(path.angle);
        for &x in self.mesh.vertices() {
            work.visit()?;
            let v = path.vertex(x);
            for (d, gap) in pad.iter_mut().enumerate() {
                let end = path.shift[d] + s * v.sine[d] + c * v.versine[d];
                let arc = 0.125 * path.angle * path.angle * v.sine[d].hypot(v.versine[d]);
                let radius = end.abs() + arc;
                if !radius.is_finite() {
                    return Err(Invalid::InsufficientPrecision.into());
                }
                // The projected prefix starts at an open boundary. Reject
                // the interval if that clearance cannot be certified.
                let lower = v.start[d] + end.min(0.) - arc;
                let upper = v.start[d] + end.max(0.) + arc;
                if lower <= 4. * ROUND || upper >= self.shape[d] as f64 - 4. * ROUND {
                    return Err(Invalid::ExteriorClearance.into());
                }
                *gap = gap.max(radius);
            }
        }
        Ok(())
    }

    pub(super) fn add(
        &self,
        column: &Column,
        body: &Body,
        wall: &mut [Sum; 4],
        work: &mut Work<'_>,
    ) -> Result<()> {
        self.triangles(column, body, work, |tri, envelope, work| {
            let mut m = tri.integrate(column.bounds, envelope, work)?[column.d];
            // Transform the time moment from local (t-1/2) to the same
            // centered variable on the whole interval, reversing if needed.
            m[3] = m[3] * self.span + m[0] * (self.start + 0.5 * self.span - 0.5);
            for (sum, x) in wall.iter_mut().zip(m) {
                sum.add(x * self.span.abs());
            }
            Ok(())
        })
    }

    pub(super) fn triangles(
        &self,
        column: &Column,
        body: &Body,
        work: &mut Work<'_>,
        mut emit: impl FnMut(Triangle<'_>, &Envelope, &mut Work<'_>) -> Result<()>,
    ) -> Result<()> {
        let bounds = column.bounds;
        let scale = &self.path.scale;
        let expanded = Bounds {
            lo: array::from_fn(|d| bounds.lo[d] - body.pad[d]),
            hi: array::from_fn(|d| bounds.hi[d] + body.pad[d]),
        }
        .padded(scale);
        let mut result = Ok(());
        let mut triangle = |mut points: [Point; 3]| -> Result<()> {
            work.visit()?;
            if body.reverse {
                points.swap(1, 2);
            }
            let tri = Triangle {
                vertices: points.map(|p| self.path.vertex(p)),
                motion: self.path,
            };
            let envelope = tri.envelope(self.shape)?;
            if envelope.touches(column.bounds) {
                emit(tri, &envelope, work)?;
            }
            Ok(())
        };
        self.mesh.visit_box(
            scale.world(expanded.lo),
            scale.world(expanded.hi),
            |points| {
                if result.is_ok() {
                    result = triangle(points);
                }
            },
        );
        result
    }
}
