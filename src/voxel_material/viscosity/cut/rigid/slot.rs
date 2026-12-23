//! Wall-relative shear in resolved portions of a narrow rectilinear slot.
use super::{
    Axis, CutCellGeometry, CutCellWall, Dof, Error, RigidWallVelocity, Row, State, Workspace,
    coordinate, divide, multiply,
};
use crate::voxel_material::viscosity::EMPTY;

#[cfg(test)]
mod tests;

struct Sample {
    cell: [usize; 3],
    point: [f64; 3],
    normal: usize,
    distance: f64,
}

impl Sample {
    // Bound the open normal ray from the patch centre by the nearest
    // possible opposite panel or one grid spacing. This deliberately
    // rejects oblique facets and uncertain edge contacts. The visibility
    // check below also guards against a roundoff gap at the source.
    fn new(cut: &CutCellGeometry, patch: &CutCellWall) -> Option<Self> {
        if cut.has_split_cell(patch.cell) {
            return None;
        }
        let a = patch.area_vector_m2;
        let d = a.iter().position(|v| *v != 0.)?;
        if (0..3).any(|j| j != d && a[j] != 0.) {
            return None;
        }
        let grid = cut.geometry();
        let h = grid.spacing()[d];
        let c = patch.centroid_m;
        let sign = a[d].signum();
        let side = usize::from(sign > 0.);
        let tol = 128. * f64::EPSILON * (c[d].abs() + h);
        let mut reach = h;
        let mut valid = true;
        let mut lo = c;
        let mut hi = c;
        lo[d] -= if side == 0 { h } else { 0. };
        hi[d] += if side == 1 { h } else { 0. };
        cut.source_mesh().visit_box(lo, hi, |tri| {
            if (0..3).any(|j| {
                tri.iter().all(|v| v[j] < lo[j] - tol) || tri.iter().all(|v| v[j] > hi[j] + tol)
            }) {
                return;
            }
            if tri.iter().any(|v| v[d] != tri[0][d]) {
                valid = false;
            }
            let gap = sign * (tri[0][d] - c[d]);
            if gap > tol {
                reach = reach.min(gap);
            }
        });
        let mut cell = coordinate(grid, patch.cell);
        let plane = grid.origin()[d] + h * (cell[d] + side) as f64;
        let width = sign * (plane - c[d]);
        if !valid || width <= tol || width > h + tol {
            return None;
        }
        // At a slot end the wet layer inside the patch's cell can vanish
        // while the fluid continues into the next cell. Sample the longer
        // section at its midpoint. A genuinely thin slit keeps its actual
        // width and contributes its stiffness to the explicit stability bound.
        let distance = if reach > 2. * width {
            let axis = Axis::ALL[d];
            let mut face = cell;
            face[d] += side;
            cell[d] = face[d].checked_sub(1 - side)?;
            let next = grid.cell_index(cell)?;
            if cut.has_split_cell(next) || cut.open_areas(axis)[grid.face_index(axis, face)?] <= 0.
            {
                return None;
            }
            0.5 * (width + reach)
        } else {
            0.5 * width.min(reach)
        };
        let mut point = c;
        point[d] += sign * distance;
        if distance <= tol || !cut.source_mesh().visible_from_wall(c, point, distance) {
            return None;
        }
        Some(Self {
            cell,
            point,
            normal: d,
            distance,
        })
    }

    // Each MAC value represents its open aperture. Require a clear path
    // from the patch to an interior point of that aperture, and a clear
    // path along the tangent through the wet sample. A positive aggregate
    // area by itself can belong to the far side of a solid.
    fn tangent(
        &self,
        state: &State,
        cut: &CutCellGeometry,
        patch: &CutCellWall,
        d: usize,
        dofs: &mut [Dof; 2],
    ) -> Result<usize, Error> {
        let grid = cut.geometry();
        let axis = Axis::ALL[d];
        let mesh = cut.source_mesh();
        let mut count = 0;
        let mut total = 0.;
        for side in [0, 1] {
            let mut face = self.cell;
            face[d] += side;
            if face[d] == 0 || face[d] == grid.counts()[d] {
                continue;
            }
            let mut neighbor = face;
            neighbor[d] -= 1 - side;
            let area = cut.open_areas(axis)[grid.face_unchecked(axis, face)];
            if area <= 0. || cut.has_split_cell(grid.cell_unchecked(neighbor)) {
                continue;
            }
            let mut point = self.point;
            point[d] = grid.origin()[d] + grid.spacing()[d] * face[d] as f64;
            if !mesh.visible_from_wall(patch.centroid_m, point, self.distance)
                || !mesh
                    .resolve_segment(self.point, point, [0.; 3])
                    .is_ok_and(|(hit, _)| hit == point)
            {
                continue;
            }
            let dof = Dof::sample(state, d, face, area)?;
            if dof.mass > 0. {
                dofs[count] = dof;
                total += area;
                count += 1;
            }
        }
        for dof in &mut dofs[..count] {
            dof.coefficient = divide(dof.coefficient, total)?;
        }
        Ok(count)
    }
}

impl Workspace {
    pub(super) fn slot_shear(
        &mut self,
        state: &State,
        cut: &CutCellGeometry,
        wall: RigidWallVelocity,
        patch: &CutCellWall,
        area: f64,
        mu: f64,
    ) -> Result<([f64; 3], f64), Error> {
        let unresolved = || Error::UnresolvedWallSample { cell: patch.cell };
        let sample = Sample::new(cut, patch).ok_or_else(unresolved)?;
        let weight = divide(multiply(mu, area)?, sample.distance)?;
        // The accessible tangents span the resolved velocity space.
        // A blind end can have just one such component. Each contributes
        // μ A / distance times one squared wall-relative velocity.
        let mut force = [0.; 3];
        let mut resolved = false;
        for (d, shear) in force.iter_mut().enumerate() {
            if d == sample.normal {
                continue;
            }
            let mut dofs = [EMPTY; 2];
            let count = sample.tangent(state, cut, patch, d, &mut dofs)?;
            if count != 0 {
                *shear =
                    self.rigid_row(state, cut, wall, &dofs[..count], weight, Row::Tangential)?[d];
                resolved = true;
            }
        }
        resolved
            .then_some((force, sample.distance))
            .ok_or_else(unresolved)
    }
}
