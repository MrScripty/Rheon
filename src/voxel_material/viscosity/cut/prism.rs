//! Transverse no slip using the wet faces of a periodic prism.
mod wedge;
use super::{
    Axis, CutCellGeometry, CutCellWall, Dof, EMPTY, VoxelMaterialError as Error,
    VoxelMaterialState as State, coordinate, divide,
};
use crate::voxel_material::{CutWallStencil, state::PrismTraction};

pub(super) struct Legs {
    pub span: usize,
    pub distance: f64,
    sampling: Sampling,
}

enum Sampling {
    Apertures([[usize; 3]; 3]),
    Wedge { cell: [usize; 3], high: [f64; 3] },
}

impl Legs {
    // A straight wall cuts off a single wet corner. Its oriented area
    // balances each open leg. Check both legs and the triangular volume
    // so a tip or a kink sharing this cell cannot use a single slope.
    pub fn new(
        cut: &CutCellGeometry,
        wall: &CutCellWall,
        area: f64,
        rule: PrismTraction,
    ) -> Option<Self> {
        let span = cut.spanning_axis()?.index();
        let grid = cut.geometry();
        let cell = coordinate(grid, wall.cell);
        if rule == PrismTraction::Wedges
            && let Some(pair) = cut.prism_pair(wall.cell)
        {
            return wedge::sample(cut, pair, cell, span);
        }
        let mut faces = [cell; 3];
        let s = wall.area_vector_m2;
        let a = (span + 1) % 3;
        let b = (span + 2) % 3;
        let volume = cut.fluid_volumes()[wall.cell];
        let triangle = s[a].abs() * s[b].abs() / (2. * grid.spacing()[span]);
        if !triangle.is_normal() {
            return None;
        }
        if volume > 0.5 * grid.cell_volume()
            && rule != PrismTraction::Triangles
            && (grid.cell_volume() - volume - triangle).abs() <= 1e-9 * triangle
        {
            return Self::corner(cut, cell, s, area, span);
        }
        if (volume - triangle).abs() > 1e-9 * volume {
            return None;
        }
        for axis in Axis::ALL {
            let d = axis.index();
            if d == span {
                continue;
            }
            let mut back = cell;
            back[d] += usize::from(s[d] < 0.);
            let open = cut.open_areas(axis);
            if open[grid.face_index(axis, back)?] != 0. {
                return None;
            }
            faces[d][d] += usize::from(s[d] > 0.);
            let front = open[grid.face_index(axis, faces[d])?];
            if (front - s[d].abs()).abs() > 1e-10 * s[d].abs() {
                return None;
            }
        }
        // Each open leg runs from distance zero to the full altitude.
        // Its first moment divided by length is half the altitude, V/A.
        // Both face averages therefore reproduce the *same* transverse
        // speed for a no-slip profile linear in wall distance.
        let distance = volume / area;
        distance.is_normal().then_some(Self {
            span,
            distance,
            sampling: Sampling::Apertures(faces),
        })
    }

    // A dry triangle leaves two full and two partly wet faces. Along a
    // straight side with equal centroid distances the neighbouring cells
    // across both partial faces are wet triangles, already sampled above.
    // Beside a turn, at least one neighbour can be mostly wet instead.
    // Each incident wall contributes its own strain on the shared face.
    fn corner(
        cut: &CutCellGeometry,
        cell: [usize; 3],
        s: [f64; 3],
        area: f64,
        span: usize,
    ) -> Option<Self> {
        let grid = cut.geometry();
        let h = grid.spacing();
        let mut faces = [cell; 3];
        let mut distances = [0.; 3];
        let mut turn = false;
        let a = (span + 1) % 3;
        let b = (span + 2) % 3;
        for (d, t) in [(a, b), (b, a)] {
            let axis = Axis::ALL[d];
            let mut front = cell;
            front[d] += usize::from(s[d] > 0.);
            faces[d][d] += usize::from(s[d] < 0.);
            let open = cut.open_areas(axis);
            let wet = open[grid.face_index(axis, faces[d])?];
            let full = h[t] * h[span];
            if !(0. < wet && wet < full)
                || (full - open[grid.face_index(axis, front)?]).abs() > 1e-10 * full
                || (full - wet - s[d].abs()).abs() > 1e-10 * s[d].abs()
            {
                return None;
            }
            let mut neighbour = cell;
            neighbour[d] = cell[d].checked_add_signed(if s[d] < 0. { 1 } else { -1 })?;
            turn |= cut.fluid_volumes()[grid.cell_index(neighbour)?] > 0.5 * grid.cell_volume();
            // The wall intersects the face at one end of the open
            // segment. Project the wet half-length onto the patch normal.
            distances[d] = 0.5 * (s[t] / area).abs() * wet / h[span];
        }
        let distance = 0.5 * (distances[a] + distances[b]);
        if !turn || !distance.is_normal() || (distances[a] - distances[b]).abs() > 1e-9 * distance {
            return None;
        }
        Some(Self {
            span,
            distance,
            sampling: Sampling::Apertures(faces),
        })
    }

    pub fn stencil(&self) -> CutWallStencil {
        match self.sampling {
            Sampling::Apertures(_) => CutWallStencil::PrismAperture {
                transverse_distance_m: self.distance,
            },
            Sampling::Wedge { high, .. } => CutWallStencil::PrismWedge {
                transverse_distance_m: self.distance,
                high_weights: high,
            },
        }
    }

    pub fn apply(
        &self,
        state: &State,
        normal: [f64; 3],
        weight: f64,
        mut visit: impl FnMut(&[Dof; 4], f64, &[(Axis, f64)]) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let a = (self.span + 1) % 3;
        let b = (self.span + 2) % 3;
        let mut dofs = [EMPTY; 4];
        let mut speed = 0.;
        for (i, (d, tangent)) in [(b, normal[a]), (a, -normal[b])].into_iter().enumerate() {
            match self.sampling {
                Sampling::Apertures(faces) => {
                    dofs[i] = Dof::sample(state, d, faces[d], tangent)?;
                }
                Sampling::Wedge { cell, high } => {
                    let mut up = cell;
                    up[d] += 1;
                    for (j, point, share) in [(i, cell, 1. - high[d]), (i + 2, up, high[d])] {
                        if share > 0. {
                            let c = state.viscous_product(tangent, share)?;
                            dofs[j] = Dof::sample(state, d, point, c)?;
                        }
                    }
                }
            }
        }
        for dof in &dofs {
            if dof.coefficient != 0. {
                let u = state.velocity[dof.axis][dof.index];
                speed = state.viscous_sum(speed + state.viscous_product(dof.coefficient, u)?)?;
            }
        }
        let k = divide(weight, self.distance)?;
        // One positive strain k (t·u)². Its transpose supplies the
        // equal and opposite fluid and solid forces, including the exact
        // same coefficients in the explicit step's row bound.
        let force = state.viscous_product(k, speed)?;
        visit(
            &dofs,
            k,
            &[
                (Axis::ALL[b], state.viscous_product(normal[a], force)?),
                (Axis::ALL[a], state.viscous_product(-normal[b], force)?),
            ],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::solid_mask::OccupiedSolid;
    use crate::voxel_material::viscosity::MaterialViscosityWorkspace;
    use crate::voxel_material::{CutWallStencil, MaterialPair, MaterialProperties};
    use crate::{CollisionMesh, GridGeometry, MeshPolicy};

    #[test]
    fn wet_leg_means_recover_linear_shear_and_its_transpose_on_a_stretched_grid() {
        const LIMIT: usize = 16 << 20;
        let h = [0.125, 0.0625, 0.25];
        let grid = GridGeometry::new([12, 12, 4], h, [0.; 3]).unwrap();
        // The sloping face is 8x + 16y = 12.5. The selected wet corner
        // has two half-open legs and a normal proportional to (1,2,0).
        let points = [0., 1.]
            .into_iter()
            .flat_map(|z| [[2., 2.], [10.5, 2.], [2., 10.5]].map(|[x, y]| [x * h[0], y * h[1], z]))
            .collect();
        let mut faces = vec![[0, 2, 1], [3, 4, 5]];
        for i in 0..3 {
            let j = (i + 1) % 3;
            faces.extend([[i, j, j + 3], [i, j + 3, i + 3]]);
        }
        let mesh = CollisionMesh::new(points, faces, MeshPolicy::ConvexSolid).unwrap();
        let cut = CutCellGeometry::from_periodic_prism(&grid, &mesh, Axis::Z, LIMIT).unwrap();
        let material = MaterialProperties::new(1., 0.4).unwrap();
        let mut state = State::new_with_solid(
            grid.clone(),
            MaterialPair::new(material, material),
            &vec![1.; grid.cell_len()],
            [false, false, true],
            Some(OccupiedSolid::Cut(cut.clone())),
            LIMIT,
        )
        .unwrap();
        state.prism_traction = Some(PrismTraction::Triangles);
        let id = grid.cell_index([5, 6, 1]).unwrap();
        let wall = cut.walls().iter().find(|w| w.cell == id).unwrap();
        let area = 0.5 * h[0].hypot(h[1]) * h[2];
        let distance = 0.25 / 8_f64.hypot(16.);
        let grad = [-2., 1., 0.75];
        // Supply only the two measured transverse face means. All other
        // transverse samples are zero. The axial field is linear throughout.
        state.velocity[0][grid.face_index(Axis::X, [6, 6, 1]).unwrap()] = grad[0] * distance;
        state.velocity[1][grid.face_index(Axis::Y, [5, 7, 1]).unwrap()] = grad[1] * distance;
        for (i, w) in state.velocity[2].iter_mut().enumerate() {
            let s = (i % 12 + i / 12 % 12) as f64 + 1. - 12.5;
            *w = grad[2] * s / 8_f64.hypot(16.);
        }
        let (tau, sample) = super::super::endpoint_shear(&state, &cut, wall).unwrap();
        let CutWallStencil::PrismAperture {
            transverse_distance_m,
        } = sample.unwrap().stencil
        else {
            panic!("missed a triangular wet corner")
        };
        assert!((transverse_distance_m - distance).abs() < 1e-14);
        let mut work = MaterialViscosityWorkspace::new(&grid, LIMIT).unwrap();
        work.cut_shear(&state, &cut, wall).unwrap();
        let mut power = 0.;
        for d in 0..3 {
            let force = 0.4 * grad[d] * area;
            assert!((tau[d] - 0.4 * grad[d]).abs() < 1e-13);
            assert!((work.wall_reaction.force_n[d] - force).abs() < 1e-13);
            assert!((work.ku[d].iter().sum::<f64>() - force).abs() < 1e-13);
            for (i, &f) in work.ku[d].iter().enumerate() {
                if f != 0. {
                    assert!(work.row_bound[d][i] > 0.);
                    power += f * state.velocity[d][i];
                }
            }
        }
        assert!(power > 0. && (work.dissipation - power).abs() < 1e-14);
    }
}
