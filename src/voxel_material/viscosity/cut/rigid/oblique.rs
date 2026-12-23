//! Wall shear in a narrow passage with no fully open sample cell.
use super::{
    Axis, CutCellGeometry, CutCellWall, Dof, Error, RigidWallVelocity, Row, State, Workspace,
    checked, coordinate, divide, multiply,
};
use crate::voxel_material::viscosity::EMPTY;

type Point = [f64; 3];

#[derive(Clone, Copy, Default)]
struct Component {
    faces: [Option<Dof>; 2],
    distance: f64,
}

struct Sample {
    components: [Component; 3],
    distance: f64,
}

struct Panel<'a> {
    cut: &'a CutCellGeometry,
    origin: Point,
    normal: Point,
    half_width: f64,
}

impl Panel<'_> {
    fn offset(&self, point: Point) -> f64 {
        (0..3)
            .map(|d| (point[d] - self.origin[d]) * self.normal[d])
            .sum()
    }

    // A split face can carry different velocities in its two openings.
    // Never use its aggregate MAC value. A positive area alone is also
    // insufficient: the actual face centre must be visible from both
    // the panel and the anchor, even across a reentrant corner.
    fn component(
        &self,
        state: &State,
        cell: [usize; 3],
        center: Point,
        d: usize,
    ) -> Result<Option<Component>, Error> {
        let grid = self.cut.geometry();
        let mesh = self.cut.source_mesh();
        let axis = Axis::ALL[d];
        let mut result = Component::default();
        let mut count = 0;
        for side in [0, 1] {
            let mut face = cell;
            face[d] += side;
            if face[d] == 0 || face[d] == grid.counts()[d] {
                continue;
            }
            let mut adjacent = face;
            adjacent[d] -= 1 - side;
            if self.cut.has_split_cell(grid.cell_unchecked(adjacent))
                || self.cut.open_areas(axis)[grid.face_unchecked(axis, face)] <= 0.
            {
                continue;
            }
            let point = grid
                .face_position(axis, face)
                .ok_or(Error::GeometryMismatch)?;
            let offset = self.offset(point);
            // Keep a one-sided sample at least a quarter projected cell
            // from the wall. A grazing face would make the row singular.
            if offset < 0.5 * self.half_width
                || !mesh.visible_from_wall(self.origin, point, offset)
                || !mesh
                    .resolve_segment(center, point, [0.; 3])
                    .is_ok_and(|(end, _)| end == point)
            {
                continue;
            }
            let dof = Dof::sample(state, d, face, 1.)?;
            if dof.mass > 0. {
                result.faces[side] = Some(dof);
                result.distance += offset;
                count += 1;
            }
        }
        if count == 0 {
            return Ok(None);
        }
        if count == 2 {
            result.distance *= 0.5;
            for dof in result.faces.iter_mut().flatten() {
                dof.coefficient = 0.5;
            }
        }
        Ok(Some(result))
    }

    fn sample(&self, state: &State, cell: usize) -> Result<Sample, Error> {
        let grid = self.cut.geometry();
        let mesh = self.cut.source_mesh();
        let p = coordinate(grid, cell);
        let mut best = None;
        let mut minimum = f64::INFINITY;
        // Use the same two-cell neighborhood as the general full-cell
        // search. Require a single visible anchor for all components.
        let range = |d: usize| p[d].saturating_sub(2)..=(p[d] + 2).min(grid.counts()[d] - 1);
        for z in range(2) {
            for y in range(1) {
                'candidate: for x in range(0) {
                    let q = [x, y, z];
                    let i = grid.cell_unchecked(q);
                    let volume = self.cut.fluid_volumes()[i];
                    if volume <= 0. || volume == grid.cell_volume() || self.cut.has_split_cell(i) {
                        continue;
                    }
                    let center = grid.cell_position(q).ok_or(Error::GeometryMismatch)?;
                    let distance = self.offset(center);
                    let length: f64 = (0..3).map(|d| (center[d] - self.origin[d]).powi(2)).sum();
                    if distance < self.half_width
                        || length >= minimum
                        || !mesh.visible_from_wall(self.origin, center, distance)
                    {
                        continue;
                    }
                    let mut components = [Component::default(); 3];
                    for (d, comp) in components.iter_mut().enumerate() {
                        let Some(pair) = self.component(state, q, center, d)? else {
                            continue 'candidate;
                        };
                        *comp = pair;
                    }
                    minimum = length;
                    best = Some(Sample {
                        components,
                        distance,
                    });
                }
            }
        }
        best.ok_or(Error::UnresolvedWallSample { cell })
    }
}

impl Workspace {
    pub(super) fn oblique_shear(
        &mut self,
        state: &State,
        cut: &CutCellGeometry,
        wall: RigidWallVelocity,
        patch: &CutCellWall,
        area: f64,
        mu: f64,
    ) -> Result<(Point, f64), Error> {
        let normal = patch.area_vector_m2.map(|x| x / area);
        let h = cut.geometry().spacing();
        let panel = Panel {
            cut,
            origin: patch.centroid_m,
            normal,
            half_width: 0.5 * (0..3).map(|d| normal[d].abs() * h[d]).sum::<f64>(),
        };
        let sample = panel.sample(state, patch.cell)?;
        // The projected offsets D of the three MAC components can differ.
        // Fit u = D g + n b for tangential shear rate g, eliminating the
        // unknown normal velocity b by n·g = 0. The resulting operator
        // D⁻¹ − (D⁻¹n)(D⁻¹n)ᵀ/(nᵀD⁻¹n) is a sum of three positive
        // cross-product rows. At equal distances it is (I − nnᵀ) / D.
        let distances = sample.components.map(|c| c.distance);
        let mut denominator = 0.;
        for d in 0..3 {
            denominator =
                checked(denominator + divide(multiply(normal[d], normal[d])?, distances[d])?)?;
        }
        let scale = multiply(mu, area)?;
        let mut force = [0.; 3];
        for (i, j) in [(1, 2), (2, 0), (0, 1)] {
            let mut dofs = [EMPTY; 4];
            let mut count = 0;
            for (d, factor) in [(i, -normal[j]), (j, normal[i])] {
                if factor == 0. {
                    continue;
                }
                for mut dof in sample.components[d].faces.into_iter().flatten() {
                    dof.coefficient = multiply(dof.coefficient, factor)?;
                    dofs[count] = dof;
                    count += 1;
                }
            }
            if count > 0 {
                let weight = divide(
                    divide(scale, distances[i])?,
                    multiply(distances[j], denominator)?,
                )?;
                let reaction =
                    self.rigid_row(state, cut, wall, &dofs[..count], weight, Row::Tangential)?;
                for (sum, value) in force.iter_mut().zip(reaction) {
                    *sum = checked(*sum + value)?;
                }
            }
        }
        Ok((force, sample.distance))
    }
}
