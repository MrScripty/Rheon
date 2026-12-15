//! Difference between pressure inferred from the staggered impulse
//! and a wall load sampled at Cartesian cell centres.
#[cfg(test)]
use crate::voxel_material::checked;
use crate::voxel_material::{VoxelMaterialError as Error, coordinate, divide, multiply};
use crate::{Axis, CutCellGeometry, CutCellWall};

/// Visit connected pressure differences in one patch's contribution to
/// F_applied − F_cell. A visit (d, L, R, w) contributes w (p_R − p_L)
/// in direction d, with w in square metres and L → R along positive d.
///
/// The staggered gradient acts on half-cell masses with effective face
/// area B = (V_L + V_R)/(2h). Aperture closure gives the same momentum
/// balance with B replaced by open area A for the cell-pressure load.
/// Each incident cell contributes (V_cell/h − A)/2 to B − A. For each
/// axis, the divergence theorem gives
///
/// ```text
/// A_high − A_low = Σ S
/// V_cell/h = (A_low + A_high)/2 − Σ δ S
/// ```
///
/// Here S is the signed outward solid patch area component and δ is its
/// centroid offset from the cell centre in grid spacings. Substitution
/// gives weights S(1/2 − δ)/2 and −S(1/2 + δ)/2 for the two links.
pub(in crate::voxel_material) fn weights(
    cut: &CutCellGeometry,
    wall: &CutCellWall,
    mut visit: impl FnMut(usize, usize, usize, f64) -> Result<(), Error>,
) -> Result<(), Error> {
    let grid = cut.geometry();
    if wall.cell >= grid.cell_len() || cut.fluid_volumes()[wall.cell] == 0. {
        return Err(Error::GeometryMismatch);
    }
    let p = coordinate(grid, wall.cell);
    for axis in Axis::ALL {
        let d = axis.index();
        let area = wall.area_vector_m2[d];
        if area == 0. {
            continue;
        }
        let mut next = p;
        next[d] += 1;
        let h = grid.spacing()[d];
        // Measure the shorter distance directly. This preserves zero at
        // grid-aligned walls and avoids subtracting nearly equal fractions.
        let plane = |k: usize| grid.origin()[d] + k as f64 * h;
        let left = wall.centroid_m[d] - plane(p[d]);
        let right = plane(next[d]) - wall.centroid_m[d];
        let (to_low, to_high) = if left.abs() <= right.abs() {
            let r = divide(left, h)?;
            (r, 1. - r)
        } else {
            let r = divide(right, h)?;
            (1. - r, r)
        };
        // A wall on an exterior-layer cell still has a full exterior
        // face. No exterior or periodic seam correction is needed.
        let open = |face| cut.open_areas(axis)[grid.face_unchecked(axis, face)] > 0.;
        let half = multiply(0.5, area)?;
        if p[d] > 0 && to_high != 0. && open(p) {
            let mut prev = p;
            prev[d] -= 1;
            visit(
                d,
                grid.cell_unchecked(prev),
                wall.cell,
                multiply(half, to_high)?,
            )?;
        }
        if next[d] < grid.counts()[d] && to_low != 0. && open(next) {
            visit(
                d,
                wall.cell,
                grid.cell_unchecked(next),
                multiply(-half, to_low)?,
            )?;
        }
    }
    Ok(())
}

// Independent volume and aperture calculation in N, once per wet cell.
#[cfg(test)]
pub(in crate::voxel_material) fn correction(
    cut: &CutCellGeometry,
    pressure: &[f64],
    cell: usize,
) -> Result<[f64; 3], Error> {
    let grid = cut.geometry();
    if pressure.len() != grid.cell_len() || cell >= grid.cell_len() {
        return Err(Error::GeometryMismatch);
    }
    let volume = cut.fluid_volumes()[cell];
    if volume == 0. {
        return Err(Error::GeometryMismatch);
    }
    let center = checked(pressure[cell])?;
    let p = coordinate(grid, cell);
    let h = grid.spacing();
    let mut force = [0.; 3];
    for axis in Axis::ALL {
        let d = axis.index();
        let area = if volume == grid.cell_volume() {
            // Match the aperture scale exactly on full links. A full
            // volume can still have a partly blocked grid-aligned face.
            multiply(h[(d + 1) % 3], h[(d + 2) % 3])?
        } else {
            divide(volume, h[d])?
        };
        for high in [false, true] {
            // The exterior layer is uncut, even when a grid-aligned
            // patch belongs to that layer. No seam term remains.
            let mut q = p;
            if high {
                q[d] += 1;
                if q[d] == grid.counts()[d] {
                    continue;
                }
            } else if q[d] == 0 {
                continue;
            } else {
                q[d] -= 1;
            }
            let face = grid.face_unchecked(axis, if high { q } else { p });
            let aperture = cut.open_areas(axis)[face];
            if aperture == 0. || aperture == area {
                continue;
            }
            let other = pressure[grid.cell_unchecked(q)];
            let jump = checked(if high { other - center } else { center - other })?;
            let share = multiply(0.5, checked(area - aperture)?)?;
            force[d] = checked(force[d] + multiply(share, jump)?)?;
        }
    }
    Ok(force)
}

#[cfg(test)]
mod tests;
