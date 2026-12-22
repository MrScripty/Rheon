//! Integrate the positive part of height above a plane on a clipped wall.
//! Revisit only the triangles in the local column. The existing wall
//! quadrature point and projected area identify its source fragment.
use super::super::super::Polygon;
use super::{Cell, Error, Point, ROUND_OFF, Result, State};
use crate::CutCellWall;
use std::array;

pub(super) fn hinge(
    state: &State,
    p: Cell,
    wall: &CutCellWall,
    d: usize,
    level: f64,
) -> Result<Option<(f64, Point)>> {
    let grid = state.geometry();
    let cut = state
        .cut_cell_geometry()
        .ok_or(Error::IncompatibleSolidGeometry)?;
    let h = grid.spacing();
    let origin = grid.cell_position(p).ok_or(Error::GeometryMismatch)?;
    let projected = |i: usize| wall.area_vector_m2[i].abs() / (h[(i + 1) % 3] * h[(i + 2) % 3]);
    let mut k = 0;
    for i in 1..3 {
        if projected(i) > projected(k) {
            k = i
        }
    }
    let area = projected(k);
    let center: Point = array::from_fn(|j| 0.5 + (wall.centroid_m[j] - origin[j]) / h[j]);
    let normal = (d + 3 - k) % 3;
    let mut found = None;
    cut.visit_column(p, k, |triangle| {
        if found.is_some() {
            return;
        }
        let mut poly = Polygon::default();
        for v in triangle {
            poly.push(array::from_fn(|j| v[(j + k) % 3]))
        }
        for a in 0..3 {
            poly = poly.clip(|v| v[a]).clip(|v| 1. - v[a]);
            if poly.len < 3 {
                return;
            }
        }
        let signed = poly.integrate(|_| 1.);
        if signed == 0. || (signed.abs() - area).abs() > 16. * ROUND_OFF * area {
            return;
        }
        for j in 0..3 {
            let offset = poly.integrate(|v| v[j] - center[(k + j) % 3]);
            if offset.abs() > 16. * ROUND_OFF * area {
                return;
            }
        }
        let above = poly.clip(|v| v[normal] - level);
        let height = above.integrate(|v| v[normal] - level) / signed;
        let mut moment = [0.; 3];
        // For affine A and B, the triangle average of A B is
        // ((sum A)(sum B) + sum(A B)) / 12 over its three vertices.
        for i in 2..above.len {
            let weight = above.area2(i - 1, i) / (24. * signed);
            let vertices = [above.vertices[0], above.vertices[i - 1], above.vertices[i]];
            let z = vertices.map(|v| v[normal] - level);
            let sum = z.iter().sum::<f64>();
            for j in 0..3 {
                let a = (k + j) % 3;
                let arm = vertices.map(|v| v[j] - center[a]);
                let value = (0..3).map(|b| arm[b] * (sum + z[b])).sum::<f64>();
                moment[a] += h[a] * weight * value;
            }
        }
        found = Some((height, moment));
    })
    .map_err(|_| Error::ArithmeticFailure)?;
    Ok(found)
}
