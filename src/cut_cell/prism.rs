//! Clip the perimeter once in the transverse plane. Triangulating each side
//! independently in 3D would leave different wall stencils on adjacent layers.
use super::{CutCellError as Error, ROUND, Scale, Sum, UPPER, clipping::Patch, grid_incident};
use crate::{Axis, CollisionMesh, GridGeometry};
use std::array;

type Point = [f64; 3];
type Result<T> = std::result::Result<T, Error>;

fn projected([a, b, c]: [Point; 3], x: usize, y: usize) -> f64 {
    (b[x] - a[x]) * (c[y] - a[y]) - (b[y] - a[y]) * (c[x] - a[x])
}

fn check_side([a, b, c]: [Point; 3], x: usize, y: usize) -> Result<()> {
    let edges = [(a, b), (b, c), (c, a)];
    if edges.iter().any(|(p, q)| p[x] == q[x] && p[y] == q[y]) {
        return Ok(()); // A span-parallel edge certifies the entire triangle.
    }

    // A subdivided side can have three distinct projected points. Test
    // collinearity on the original coordinates. Rounding even the first
    // subtraction in a normal calculation can hide a slight taper.
    // Accumulate the six shoelace products as a fixed expansion of up to
    // twelve terms, retaining the exact residual of each product and sum.
    let mut terms = [0.0; 12];
    let mut len = 0;
    for (p, q) in edges {
        for (u, v) in [(p[x], q[y]), (-p[y], q[x])] {
            let product = u * v;
            // A 106-bit product must fit down to its lowest possible bit.
            if u != 0.0 && v != 0.0 && product.abs() <= 2.0 * f64::MIN_POSITIVE / f64::EPSILON {
                return Err(Error::InsufficientPrecision);
            }
            for mut value in [product, u.mul_add(v, -product)] {
                for term in &mut terms[..len] {
                    let mut pair = Sum::default();
                    pair.add(*term);
                    pair.add(value);
                    *term = pair.error;
                    value = pair.sum;
                }
                terms[len] = value;
                len += 1;
            }
        }
    }
    if terms.iter().any(|&value| value != 0.0) {
        return Err(Error::InvalidShell);
    }
    Ok(())
}

pub(super) fn integrate(
    mesh: &CollisionMesh,
    grid: &GridGeometry,
    scale: &Scale,
    axis: Axis,
    mut emit: impl FnMut([usize; 3], Patch<'_>) -> Result<()>,
) -> Result<(f64, Point)> {
    let z = axis.index();
    let (x, y) = ((z + 1) % 3, (z + 2) % 3);
    let layers = grid.counts()[z];
    let mut caps = [Sum::default(); 2];
    let mut moment = [Sum::default(); 3];
    // The mesh is already a connected convex shell. All faces except the
    // two caps must contain the axial direction, including subdivided sides.
    for triangle in mesh.triangles() {
        let world = triangle.map(|i| mesh.vertices()[i]);
        let points = world.map(|p| scale.lattice(p));
        let side = if points.iter().all(|p| p[z] == 0.0) {
            0
        } else if points.iter().all(|p| p[z] == layers as f64) {
            1
        } else {
            check_side(world, x, y)?;
            continue;
        };
        let area = 0.5 * projected(points, x, y);
        if !area.is_normal() || area * caps[side].value() < 0.0 {
            return Err(Error::InsufficientPrecision);
        }
        caps[side].add(area);
        if side == 0 {
            for d in [x, y] {
                moment[d].add(area * (points[0][d] + points[1][d] + points[2][d]) / 3.0);
            }
        }
    }
    let [lower, upper] = caps.map(Sum::value);
    if lower * upper >= 0.0 {
        return Err(Error::InvalidShell);
    }
    if (lower + upper).abs() > 16.0 * ROUND * lower.abs() {
        return Err(Error::InsufficientPrecision);
    }
    let mut center = moment.map(|m| m.value() / lower);
    center[z] = 0.5 * layers as f64;

    // Each perimeter edge belongs to exactly one side triangle and one
    // bottom triangle, with opposite orientations. Use the side winding.
    let mut remaining = 8_000_000_usize;
    for triangle in mesh.triangles() {
        let points = triangle.map(|i| scale.lattice(mesh.vertices()[i]));
        let Some(k) = points.iter().position(|p| p[z] != 0.0) else {
            continue;
        };
        let mut a = points[(k + 1) % 3];
        let mut b = points[(k + 2) % 3];
        if a[z] != 0.0 || b[z] != 0.0 {
            continue;
        }
        if lower > 0.0 {
            std::mem::swap(&mut a, &mut b);
        }
        split(a, b, x, b[y] - a[y], |i, u, v| {
            split(u, v, y, a[x] - b[x], |j, lo, hi| {
                remaining = remaining
                    .checked_sub(layers)
                    .ok_or(Error::RasterizationLimit)?;
                let mut cell = [0; 3];
                cell[x] = i;
                cell[y] = j;
                let mut area = [0.0; 3];
                area[x] = hi[y] - lo[y];
                area[y] = lo[x] - hi[x];
                // Independent uniform coordinates along the clipped segment
                // and along one cell of span have variance 1/12 each.
                let covariance = UPPER.map(|(r, s)| {
                    ((hi[r] - lo[r]) * (hi[s] - lo[s]) + f64::from(r == z && s == z)) / 12.0
                });
                let aligned = [x, y]
                    .iter()
                    .any(|&d| lo[d] == hi[d] && lo[d].fract() == 0.0);
                let mut midpoint = array::from_fn(|d| 0.5 * (lo[d] + hi[d]));
                let mut corners = [lo, hi, hi, lo];
                for layer in 0..layers {
                    cell[z] = layer;
                    midpoint[z] = layer as f64 + 0.5;
                    for (k, p) in corners.iter_mut().enumerate() {
                        p[z] = (layer + k / 2) as f64;
                    }
                    emit(
                        cell,
                        Patch {
                            points: &corners,
                            center: midpoint,
                            area,
                            covariance,
                            aligned,
                            beyond: None,
                        },
                    )?;
                }
                Ok(())
            })
        })?;
    }
    Ok((lower.abs() * layers as f64, center))
}

// Split a directed segment at integer planes, sharing each intersection
// exactly. On a coincident plane only the cell on the wet side owns the edge.
fn split(
    a: Point,
    b: Point,
    d: usize,
    normal: f64,
    mut emit: impl FnMut(usize, Point, Point) -> Result<()>,
) -> Result<()> {
    let reversed = a[d] > b[d];
    let (lo, hi) = if reversed { (b, a) } else { (a, b) };
    if lo[d] == hi[d] && lo[d].fract() == 0.0 {
        let cell = (lo[d] as usize)
            .checked_sub(usize::from(normal < 0.0))
            .ok_or(Error::InsufficientPrecision)?;
        return emit(cell, a, b);
    }
    let mut start = lo;
    for cell in lo[d].floor() as usize..hi[d].ceil() as usize {
        let plane = (cell + 1) as f64;
        let end = if plane >= hi[d] {
            hi
        } else {
            let (u, v) = if plane - lo[d] <= hi[d] - plane {
                (lo, hi)
            } else {
                (hi, lo)
            };
            let t = (plane - u[d]) / (v[d] - u[d]);
            let mut p = array::from_fn(|k| grid_incident(u[k] + t * (v[k] - u[k])));
            p[d] = plane;
            p
        };
        if reversed {
            emit(cell, end, start)?;
        } else {
            emit(cell, start, end)?;
        }
        start = end;
    }
    Ok(())
}
