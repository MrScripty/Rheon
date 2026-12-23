//! Diagnostic pressure integral for a single planar wall fragment. Cell
//! pressures are Cartesian point samples, including those in cut cells.
use crate::voxel_material::{VoxelMaterialError, checked, coordinate, divide, multiply};
use crate::{Axis, CutCellGeometry, CutCellWall};

#[cfg(test)]
mod tests;

type Cell = [usize; 3];

fn neighbor(cut: &CutCellGeometry, p: Cell, axis: Axis, high: bool) -> Option<Cell> {
    let grid = cut.geometry();
    let mut q = p;
    let d = axis.index();
    q[d] = if high { p[d] + 1 } else { p[d].checked_sub(1)? };
    let i = grid.cell_index(q)?;
    let face = grid.face_unchecked(axis, if high { q } else { p });
    (cut.open_areas(axis)[face] > 0. && cut.fluid_volumes()[i] > 0.).then_some(q)
}

#[derive(Clone, Copy)]
struct Sample {
    cell: Cell,
    delta: f64,
}

/// Average the quadratic over the actual patch using its central second
/// moments. Return None if any of the nine nonconstant coefficients lacks
/// an open stencil. Coordinates in cell widths keep the differences bounded
/// independently of the physical spacing or grid aspect ratio.
pub(in crate::voxel_material) fn mean(
    cut: &CutCellGeometry,
    wall: &CutCellWall,
    pressure: &[f64],
) -> Result<Option<f64>, VoxelMaterialError> {
    let grid = cut.geometry();
    if pressure.len() != grid.cell_len()
        || wall.cell >= pressure.len()
        || cut.fluid_volumes()[wall.cell] <= 0.
    {
        return Err(VoxelMaterialError::GeometryMismatch);
    }
    let p = coordinate(grid, wall.cell);
    let x = grid
        .cell_position(p)
        .ok_or(VoxelMaterialError::GeometryMismatch)?;
    let h = grid.spacing();
    let covariance = wall.covariance_m2();
    let mut offset = [0.; 3];
    for d in 0..3 {
        offset[d] = divide(wall.centroid_m[d] - x[d], h[d])?;
    }
    let moment = |i: usize, j: usize| {
        let central = divide(divide(covariance[i][j], h[i])?, h[j])?;
        checked(central + multiply(offset[i], offset[j])?)
    };

    // Add the gauge only once, after evaluating every pressure difference.
    let base = checked(pressure[wall.cell])?;
    let delta = |q| checked(checked(pressure[grid.cell_unchecked(q)])? - base);
    let mut sides = [[None; 2]; 3];
    let mut change = 0.;
    for axis in Axis::ALL {
        let d = axis.index();
        for (side, value) in sides[d].iter_mut().enumerate() {
            if let Some(cell) = neighbor(cut, p, axis, side == 1) {
                *value = Some(Sample {
                    cell,
                    delta: delta(cell)?,
                });
            }
        }
        // Fit g*t + b*t² at t=±1 or at t=s,2s on the open side.
        let (g, b) = match sides[d] {
            [Some(lo), Some(hi)] => (
                multiply(0.5, checked(hi.delta - lo.delta)?)?,
                multiply(0.5, checked(hi.delta + lo.delta)?)?,
            ),
            [Some(near), None] | [None, Some(near)] => {
                let high = sides[d][1].is_some();
                let Some(far) = neighbor(cut, near.cell, axis, high) else {
                    return Ok(None);
                };
                let b = checked(multiply(0.5, delta(far)?)? - near.delta)?;
                let slope = checked(near.delta - b)?;
                (if high { slope } else { -slope }, b)
            }
            [None, None] => return Ok(None),
        };
        change = checked(change + multiply(g, offset[d])?)?;
        change = checked(change + multiply(b, moment(d, d)?)?)?;
    }

    for (i, j) in [(0, 1), (0, 2), (1, 2)] {
        // Average every available mixed difference. Both two-edge paths
        // must be open, even if the diagonal itself is a wet cell.
        let mut sum = 0.;
        let mut count = 0.;
        for (a, left) in sides[i].iter().enumerate() {
            let Some(left) = left else { continue };
            for (b, right) in sides[j].iter().enumerate() {
                let Some(right) = right else { continue };
                let Some(q) = neighbor(cut, left.cell, Axis::ALL[j], b == 1) else {
                    continue;
                };
                if neighbor(cut, right.cell, Axis::ALL[i], a == 1).is_none() {
                    continue;
                }
                let cross = checked(checked(delta(q)? - left.delta)? - right.delta)?;
                sum = checked(sum + if a == b { cross } else { -cross })?;
                count += 1.;
            }
        }
        if count == 0. {
            return Ok(None);
        }
        change = checked(change + multiply(divide(sum, count)?, moment(i, j)?)?)?;
    }
    checked(base + change).map(Some)
}
