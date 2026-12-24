//! Local measures of closed oriented triangle shells. A shared outward
//! orientation is determined once. Only BVH candidates for a subcell or
//! projected column are clipped at each query.
mod polygon;
mod projection;
#[cfg(test)]
mod tests;

use super::{Axis, Bounds, CollisionMesh, Error, Point, Result, Scale, integral::Integral};
use crate::cut_cell::{ROUND, Sum, clipping};
use polygon::Polygon;
use std::array;

pub(super) struct Shell<'a> {
    mesh: &'a CollisionMesh,
    scale: Scale,
    sign: f64,
}

pub(super) struct Section<'a> {
    mesh: &'a CollisionMesh,
    scale: Scale,
    sign: f64,
    cell: Point,
}

fn copy_scale(scale: &Scale) -> Scale {
    Scale {
        origin: scale.origin,
        h: scale.h,
        face: scale.face,
    }
}

impl<'a> Shell<'a> {
    /// A single admitted shell or a uniformly outward-wound collection.
    pub fn new(mesh: &'a CollisionMesh, scale: &Scale) -> Result<Self> {
        let (signed, _) = clipping::measure(mesh, scale)?;
        Self::with_orientation(mesh, scale, signed.signum())
    }

    pub fn with_orientation(mesh: &'a CollisionMesh, scale: &Scale, sign: f64) -> Result<Self> {
        if sign.abs() != 1. {
            return Err(Error::InvalidShell);
        }
        Ok(Self {
            mesh,
            scale: copy_scale(scale),
            sign,
        })
    }

    #[cfg(test)]
    pub fn orientation(&self) -> f64 {
        self.sign
    }

    pub fn local(&self, p: [usize; 3]) -> Result<Section<'a>> {
        if p.iter()
            .any(|&k| k as u64 >= crate::geometry::MAX_GRID_EDGE)
        {
            return Err(Error::UnsupportedGrid);
        }
        Ok(Section {
            mesh: self.mesh,
            scale: copy_scale(&self.scale),
            sign: self.sign,
            cell: p.map(|i| i as f64),
        })
    }
}

fn empty(bounds: Bounds) -> Result<bool> {
    if (0..3).any(|d| bounds.lo[d] < 0. || bounds.hi[d] > 1.) {
        return Err(Error::InsufficientPrecision);
    }
    degenerate(bounds)
}

/// As [empty] for a box that can reach outside of the voxel.
fn degenerate(bounds: Bounds) -> Result<bool> {
    if bounds
        .lo
        .into_iter()
        .chain(bounds.hi)
        .any(|x| !x.is_finite())
    {
        return Err(Error::InsufficientPrecision);
    }
    if (0..3).any(|d| bounds.hi[d] <= bounds.lo[d]) {
        return Ok(true);
    }
    Ok(false)
}

fn normal([a, b, c]: [Point; 3]) -> Point {
    array::from_fn(|d| {
        let e = (d + 1) % 3;
        let f = (d + 2) % 3;
        (b[e] - a[e]) * (c[f] - a[f]) - (b[f] - a[f]) * (c[e] - a[e])
    })
}

fn major(n: Point) -> usize {
    let mut d = 0;
    for i in 1..3 {
        if n[i].abs() > n[d].abs() {
            d = i
        }
    }
    d
}

impl Section<'_> {
    /// The inverse trajectory of a fixed world point may extend beyond
    /// this voxel. Include nearby facets there as well. To exclude a
    /// crossing, each candidate triangle's plane must stay on one side
    /// of the chord even with the curvature margin.
    pub fn misses_surface(&self, start: Point, end: Point, pad: Point) -> Result<bool> {
        let bounds = Bounds {
            lo: array::from_fn(|d| start[d].min(end[d]) - pad[d]),
            hi: array::from_fn(|d| start[d].max(end[d]) + pad[d]),
        };
        let mut clear = true;
        self.visit(bounds, None, |tri| {
            if clear {
                let n = normal(tri);
                let side = |p: Point| (0..3).map(|d| (p[d] - tri[0][d]) * n[d]).sum::<f64>();
                let margin = (0..3).map(|d| n[d].abs() * pad[d]).sum::<f64>();
                clear = side(start).min(side(end)) > margin || side(start).max(side(end)) < -margin;
            }
            Ok(())
        })?;
        Ok(clear)
    }

    // Extend only the integration axis to the end of the mesh. A triangle
    // outside the clipped cell can still bound the solid within the cell.
    fn visit(
        &self,
        bounds: Bounds,
        ray: Option<(usize, f64, f64)>,
        mut emit: impl FnMut([Point; 3]) -> Result<()>,
    ) -> Result<()> {
        let mut lo = self
            .scale
            .world(array::from_fn(|d| self.cell[d] + bounds.lo[d] - ROUND));
        let mut hi = self
            .scale
            .world(array::from_fn(|d| self.cell[d] + bounds.hi[d] + ROUND));
        if let Some((d, at, direction)) = ray {
            let (min, max) = self.mesh.bounds();
            let base =
                self.scale.origin[d] + (self.cell[d] + at - direction * ROUND) * self.scale.h[d];
            if direction > 0. {
                lo[d] = base;
                hi[d] = max[d];
            } else {
                lo[d] = min[d];
                hi[d] = base;
            }
        }
        let mut result = Ok(());
        self.mesh.visit_box(lo, hi, |triangle| {
            if result.is_err() {
                return;
            }
            let mut local = triangle.map(|x| {
                let q = self.scale.lattice(x);
                array::from_fn(|d| q[d] - self.cell[d])
            });
            if self.sign < 0. {
                local.swap(1, 2);
            }
            result = emit(local);
        });
        result
    }

    /// Original mesh facets only, including real caps. Unit normals point
    /// out of the solid. Vertices and normals are in local lattice units.
    /// The box can reach outside of the voxel.
    pub fn facets(
        &self,
        bounds: Bounds,
        mut emit: impl FnMut(Point, &[Point]) -> Result<()>,
    ) -> Result<()> {
        if degenerate(bounds)? {
            return Ok(());
        }
        self.visit(bounds, None, |triangle| {
            let n = normal(triangle);
            let mut polygon = Polygon::new(triangle);
            for d in 0..3 {
                let lo = bounds.lo[d];
                let hi = bounds.hi[d];
                // Aligned walls are owned only by the wet control.
                if (n[d] < 0. && triangle.iter().all(|v| v[d] == lo))
                    || (n[d] > 0. && triangle.iter().all(|v| v[d] == hi))
                {
                    return Ok(());
                }
                polygon = polygon.slab(d, lo, hi)?;
                if polygon.empty() {
                    return Ok(());
                }
            }
            let size = n[0].hypot(n[1]).hypot(n[2]);
            if !size.is_normal() {
                return Err(Error::InsufficientPrecision);
            }
            let axis = major(n);
            if polygon.triangles().all(|tri| normal(tri)[axis] == 0.) {
                return Ok(());
            }
            emit(n.map(|x| x / size), polygon.points())
        })
    }

    pub fn walls(
        &self,
        bounds: Bounds,
        mut emit: impl FnMut(Point, Integral) -> Result<()>,
    ) -> Result<()> {
        self.facets(bounds, |n, points| {
            let d = major(n);
            let mut area = Sum::default();
            let mut first = [Sum::default(); 3];
            for edge in points[1..].windows(2) {
                let tri = [points[0], edge[0], edge[1]];
                let a = normal(tri)[d] / (2. * n[d]);
                area.add(a);
                for (j, sum) in first.iter_mut().enumerate() {
                    sum.add((tri[0][j] + tri[1][j] + tri[2][j]) * (a / 3.));
                }
            }
            let value = area.value();
            if value == 0. {
                return Ok(());
            }
            if value < 0. || !value.is_normal() {
                return Err(Error::InsufficientPrecision);
            }
            emit(
                n,
                Integral {
                    value,
                    moment: first.map(Sum::value),
                },
            )
        })
    }
}
