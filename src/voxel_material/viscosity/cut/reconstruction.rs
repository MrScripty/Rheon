//! Postprocessing only. Each component is fitted at its own staggered
//! positions. No interpolated values from partially filled faces enter the fit.
use super::{
    CutCellGeometry, CutCellWall, VoxelMaterialError, VoxelMaterialState, checked, coordinate,
    patch_area,
};
use crate::{Axis, MeshPolicy};

/// Two endpoint estimates of tangential traction on the same solid patch.
#[derive(Debug, Clone, Copy)]
pub struct CutWallEstimate<'a> {
    pub wall: &'a CutCellWall,
    /// The operator used in the momentum balance, evaluated at the endpoint.
    pub matched_pa: [f64; 3],
    /// Local no-slip quadratic fit. Absent when any velocity component lacks
    /// a sufficiently independent set of visible, same-viscosity samples.
    pub quadratic_pa: Option<[f64; 3]>,
}

impl VoxelMaterialState {
    /// Compare instantaneous wall shear with a local polynomial reconstruction
    /// in world XYZ (Pa). Does not change the simulation or its interval loads.
    /// Use on smooth resolved flow. A fit near a sharp edge or on an
    /// under-resolved boundary layer does not establish the physical peak.
    pub fn cut_wall_shear_estimates(
        &self,
    ) -> impl Iterator<Item = Result<CutWallEstimate<'_>, VoxelMaterialError>> {
        self.cut_wall_shear_pa().map(move |sample| {
            let (wall, matched_pa) = sample?;
            let cut = self
                .cut_cell_geometry()
                .ok_or(VoxelMaterialError::GeometryMismatch)?;
            Ok(CutWallEstimate {
                wall,
                matched_pa,
                quadratic_pa: reconstruct(self, cut, wall)?,
            })
        })
    }
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

// Streaming QR of the weighted design matrix and velocity column. Givens
// rotations avoid forming the normal equations on one-sided stencils.
#[derive(Default)]
struct Fit {
    r: [[f64; 10]; 9],
    count: usize,
}

impl Fit {
    fn add(&mut self, [x, y, z]: [f64; 3], speed: f64) {
        // No constant term. The fitted velocity is zero at the wall centroid.
        let scale = 1. / (1. + x * x + y * y + z * z);
        let mut row = [x, y, z, x * x, y * y, z * z, x * y, x * z, y * z, speed].map(|v| v * scale);
        self.count += 1;
        for (i, tri) in self.r.iter_mut().enumerate() {
            if row[i] == 0. {
                continue;
            }
            let length = tri[i].hypot(row[i]);
            let (c, s) = (tri[i] / length, row[i] / length);
            tri[i] = length;
            for j in i + 1..10 {
                (tri[j], row[j]) = (c * tri[j] + s * row[j], c * row[j] - s * tri[j]);
            }
        }
    }

    fn slope(&self) -> Result<Option<[f64; 3]>, VoxelMaterialError> {
        let scale = self
            .r
            .iter()
            .enumerate()
            .map(|(i, row)| row[i])
            .fold(0., f64::max);
        if self.count < 10
            || self
                .r
                .iter()
                .enumerate()
                .any(|(i, row)| row[i] <= scale * 1e-6)
        {
            return Ok(None);
        }
        let mut coefficients = [0.; 9];
        for i in (0..9).rev() {
            let row = self.r[i];
            let rhs = (i + 1..9).fold(row[9], |v, j| v - row[j] * coefficients[j]);
            coefficients[i] = checked(rhs / row[i])?;
        }
        Ok(Some([coefficients[0], coefficients[1], coefficients[2]]))
    }
}

fn reconstruct(
    state: &VoxelMaterialState,
    cut: &CutCellGeometry,
    wall: &CutCellWall,
) -> Result<Option<[f64; 3]>, VoxelMaterialError> {
    let grid = cut.geometry();
    let h = grid.spacing();
    let area = patch_area(wall)?;
    let normal = wall.area_vector_m2.map(|a| a / area);
    let mu = state.materials.viscosity(state.liquid_fraction[wall.cell]);
    let center = coordinate(grid, wall.cell);
    let same_fluid = |p| {
        grid.cell_index(p).is_some_and(|i| {
            cut.fluid_volumes()[i] == grid.cell_volume()
                && (state.materials.viscosity(state.liquid_fraction[i]) - mu).abs()
                    <= (32. * f64::EPSILON) * mu
        })
    };
    let general = cut.source_mesh().policy() == MeshPolicy::TwoSidedSurface;
    let mut gradient = [0.; 3];
    for axis in Axis::ALL {
        let d = axis.index();
        // A concave corner may leave only two distinct sample planes
        // along two axes. Widen just that component by one cell if needed.
        let sample = |radius: usize| {
            let range = |d: usize| center[d].saturating_sub(radius)..=center[d] + radius;
            let mut fit = Fit::default();
            for z in range(2) {
                for y in range(1) {
                    for x in range(0) {
                        let q = [x, y, z];
                        if q[d] == 0 || !same_fluid(q) {
                            continue;
                        }
                        let mut low = q;
                        low[d] -= 1;
                        if !same_fluid(low) {
                            continue;
                        }
                        let position = grid
                            .face_position(axis, q)
                            .ok_or(VoxelMaterialError::GeometryMismatch)?;
                        let dx = std::array::from_fn(|i| position[i] - wall.centroid_m[i]);
                        let scaled: [f64; 3] = std::array::from_fn(|i| dx[i] / h[i]);
                        let distance = dot(normal, dx);
                        if distance <= 0.
                            || scaled.iter().any(|v| v.abs() >= radius as f64)
                            || (general
                                && !cut.source_mesh().visible_from_wall(
                                    wall.centroid_m,
                                    position,
                                    distance,
                                ))
                        {
                            continue;
                        }
                        fit.add(scaled, state.velocity[d][grid.face_unchecked(axis, q)]);
                    }
                }
            }
            fit.slope()
        };
        let slope = match sample(3)? {
            Some(slope) => slope,
            None => match sample(4)? {
                Some(slope) => slope,
                None => return Ok(None),
            },
        };
        gradient[d] = checked(dot(normal, std::array::from_fn(|i| slope[i] / h[i])))?;
    }
    let normal_part = dot(normal, gradient);
    let mut tau = [0.; 3];
    for d in 0..3 {
        tau[d] = checked(mu * (gradient[d] - normal[d] * normal_part))?;
    }
    Ok(Some(tau))
}

#[cfg(test)]
pub(super) mod alignment;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod geometry_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        CollisionMesh, GridGeometry,
        solid_mask::OccupiedSolid,
        voxel_material::{MaterialPair, MaterialProperties},
    };

    #[test]
    fn a_single_plane_of_samples_does_not_determine_wall_slope() {
        let mut fit = Fit::default();
        for i in -2..=2 {
            for j in -2..=2 {
                fit.add([1., i as f64, j as f64], 1.);
            }
        }
        assert_eq!(fit.slope().unwrap(), None);
    }

    // Fixed cylinder radius, refined facet count. Compare to the smooth
    // cylinder, so the result includes chord and normal discretization error.
    fn cylinder_error(n: usize) -> [f64; 2] {
        const R: f64 = 0.25;
        const LIMIT: usize = 128 << 20;
        let sides = 2 * n;
        let mut vertices = vec![[0.5, 0.5, 0.1875], [0.5, 0.5, 0.8125]];
        let mut triangles = Vec::new();
        for i in 0..sides {
            let (s, c) = (std::f64::consts::TAU * i as f64 / sides as f64).sin_cos();
            for z in [0.1875, 0.8125] {
                vertices.push([0.5 + R * c, 0.5 + R * s, z]);
            }
            let a = 2 + 2 * i;
            let b = 2 + 2 * ((i + 1) % sides);
            triangles.extend([
                [0, b, a],
                [1, a + 1, b + 1],
                [a, b, b + 1],
                [a, b + 1, a + 1],
            ]);
        }
        let mesh = CollisionMesh::new(vertices, triangles, MeshPolicy::ConvexSolid).unwrap();
        let grid = GridGeometry::new([n as u64; 3], [1. / n as f64; 3], [0.; 3]).unwrap();
        let cut = CutCellGeometry::from_convex_mesh(&grid, &mesh, LIMIT).unwrap();
        let fluid = MaterialProperties::new(1., 0.2).unwrap();
        let mut state = VoxelMaterialState::new_with_solid(
            grid.clone(),
            MaterialPair::new(fluid, fluid),
            &vec![1.; grid.cell_len()],
            [false; 3],
            Some(OccupiedSolid::Cut(cut)),
            LIMIT,
        )
        .unwrap();
        for z in 1..n {
            for y in 0..n {
                for x in 0..n {
                    let q = [x, y, z];
                    if state.face_active(Axis::Z, q) {
                        let [px, py, _] = grid.face_position(Axis::Z, q).unwrap();
                        let radius = (px - 0.5).hypot(py - 0.5);
                        state.velocity[2][grid.face_unchecked(Axis::Z, q)] =
                            4. * (radius - R).max(0.);
                    }
                }
            }
        }
        let mut area = 0.;
        let mut errors = [0.; 2];
        for sample in state.cut_wall_shear_estimates() {
            let e = sample.unwrap();
            if !(0.375..0.625).contains(&e.wall.centroid_m[2]) {
                continue;
            }
            let a = patch_area(e.wall).unwrap();
            area += a;
            for (i, tau) in [e.matched_pa, e.quadratic_pa.unwrap()]
                .into_iter()
                .enumerate()
            {
                assert!(tau[0].abs() < 1e-13 && tau[1].abs() < 1e-13);
                errors[i] += a * (tau[2] / 0.8 - 1.).powi(2);
            }
        }
        let result = errors.map(|e| (e / area).sqrt());
        eprintln!(
            "CYLINDER {n} matched={:.6e} fit={:.6e} area={area:.6}",
            result[0], result[1]
        );
        assert!(area > 0.38 && area < 0.40);
        result
    }

    #[test]
    fn axial_shear_on_refined_faceted_cylinders() {
        let errors = [16, 32, 48].map(cylinder_error);
        for [matched, fit] in errors {
            assert!(fit < matched);
        }
        assert!(errors[2][1] < errors[0][1]);
    }
}
