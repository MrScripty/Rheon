mod cubic;
mod planar;
mod reconstruction;
use super::{
    Dof, EMPTY, MaterialViscosityWorkspace, VoxelMaterialError, VoxelMaterialState, checked,
    divide, multiply,
};
use crate::voxel_material::{CutWallStencil, coordinate};
use crate::{Axis, CutCellGeometry, CutCellWall};
pub use cubic::{CubicWallShear, CutWallCubicEstimate};
pub use reconstruction::CutWallEstimate;

// Choose the nearest Cartesian velocity sample with a full cell on the
// fluid side of the supporting plane. The outward corner shift spans that
// half-space for a convex object with one clear exterior layer. The wall
// distance in the normal derivative is measured from the actual patch.
// This avoids interpreting velocities carried by two half cells as if they
// were sampled in a sliver an arbitrarily small distance from the wall.
fn sample(
    cut: &CutCellGeometry,
    wall: &CutCellWall,
    normal: [f64; 3],
) -> Result<([usize; 3], f64), VoxelMaterialError> {
    let grid = cut.geometry();
    let cell = coordinate(grid, wall.cell);
    let h = grid.spacing();
    let half = 0.5 * (0..3).map(|d| normal[d].abs() * h[d]).sum::<f64>();
    let mut best = None;
    let mut minimum = f64::INFINITY;
    // A concave notch may have a second wall in the outward octant.
    // Search both transverse directions and check actual line of sight.
    let general = cut.source_mesh().policy() == crate::MeshPolicy::TwoSidedSurface;
    let candidates = if general { 27 } else { 8 };
    for mask in 0..candidates {
        let mut q = cell;
        for d in 0..3 {
            if general {
                q[d] = (q[d] + (mask / 3_usize.pow(d as u32)) % 3).saturating_sub(1);
            } else if mask & (1 << d) != 0 {
                q[d] = if normal[d] >= 0.0 {
                    q[d] + 1
                } else {
                    q[d].saturating_sub(1)
                };
            }
        }
        let Some(i) = grid.cell_index(q) else {
            continue;
        };
        if cut.fluid_volumes()[i] != grid.cell_volume() {
            continue;
        }
        let position = grid
            .cell_position(q)
            .ok_or(VoxelMaterialError::GeometryMismatch)?;
        let mut distance = 0.0;
        let mut length_sq = 0.0;
        for d in 0..3 {
            let dx = position[d] - wall.centroid_m[d];
            distance += normal[d] * dx;
            length_sq += dx * dx;
        }
        // A clipped centroid can be exactly on a cell face. Permit
        // subtraction error at large absolute coordinates, but require
        // a resolved normal distance even there.
        let roundoff = 16.0 * f64::EPSILON * position.iter().map(|v| v.abs()).sum::<f64>();
        if distance >= half - roundoff.min(0.5 * half)
            && length_sq < minimum
            && (!general
                || cut
                    .source_mesh()
                    .visible_from_wall(wall.centroid_m, position, distance))
        {
            best = Some((q, distance));
            minimum = length_sq;
        }
    }
    best.ok_or(VoxelMaterialError::UnresolvedWallSample { cell: wall.cell })
}

type Sample = ([usize; 3], f64);

#[derive(Clone, Copy)]
pub(in crate::voxel_material) struct WallSample {
    pub anchor: Sample,
    pub distance: f64,
    pub stencil: CutWallStencil,
}

impl WallSample {
    fn full(anchor: Sample) -> Self {
        Self {
            anchor,
            distance: anchor.1,
            stencil: CutWallStencil::FullCell,
        }
    }
}

// Each cross-product component contributes one strain and two signed
// force components. Keep identical interpolation, signs and summation order
// for the explicit operator and an instantaneous diagnostic.
fn visit_terms(
    state: &VoxelMaterialState,
    cut: &CutCellGeometry,
    wall: &CutCellWall,
    area: f64,
    mut visit: impl FnMut(&[Dof; 4], f64, &[(Axis, f64)]) -> Result<(), VoxelMaterialError>,
) -> Result<Option<WallSample>, VoxelMaterialError> {
    let mu = state.materials.viscosity(state.liquid_fraction[wall.cell]);
    if mu == 0.0 {
        return Ok(None);
    }
    let normal = wall.area_vector_m2.map(|a| a / area);
    let (cell, distance) = sample(cut, wall, normal)?;
    if state.uses_planar_wall_traction()
        && let Some(stencil) = planar::Stencil::new(state, cut, wall, (cell, distance))
    {
        return stencil.apply(state, multiply(mu, area)?, visit).map(Some);
    }
    let mut interpolation = [[EMPTY; 2]; 3];
    for (d, pair) in interpolation.iter_mut().enumerate() {
        let mut high = cell;
        high[d] += 1;
        *pair = [
            Dof::sample(state, d, cell, 0.5)?,
            Dof::sample(state, d, high, 0.5)?,
        ];
    }
    let stiffness = divide(multiply(mu, area)?, distance)?;
    for d in 0..3 {
        let a = (d + 1) % 3;
        let b = (d + 2) % 3;
        let mut dofs = [EMPTY; 4];
        let mut speed = 0.0;
        for (i, dof) in dofs.iter_mut().enumerate() {
            let (component, scale) = if i < 2 {
                (b, normal[a])
            } else {
                (a, -normal[b])
            };
            *dof = interpolation[component][i % 2];
            dof.coefficient = multiply(dof.coefficient, scale)?;
            speed =
                checked(speed + multiply(dof.coefficient, state.velocity[component][dof.index])?)?;
        }
        let reaction = multiply(stiffness, speed)?;
        visit(
            &dofs,
            stiffness,
            &[
                (Axis::ALL[b], multiply(normal[a], reaction)?),
                (Axis::ALL[a], multiply(-normal[b], reaction)?),
            ],
        )?;
    }
    Ok(Some(WallSample::full((cell, distance))))
}

fn patch_area(wall: &CutCellWall) -> Result<f64, VoxelMaterialError> {
    let [x, y, z] = wall.area_vector_m2;
    checked(x.hypot(y).hypot(z))
}

// The endpoint stress and its velocity sample share one line-of-sight
// search. An inviscid wall has no strain terms or operator sample.
fn endpoint_shear(
    state: &VoxelMaterialState,
    cut: &CutCellGeometry,
    wall: &CutCellWall,
) -> Result<([f64; 3], Option<WallSample>), VoxelMaterialError> {
    let area = patch_area(wall)?;
    let mut force = [0.; 3];
    let point = visit_terms(state, cut, wall, area, |_, _, terms| {
        for &(axis, value) in terms {
            let f = &mut force[axis.index()];
            *f = checked(*f + value)?;
        }
        Ok(())
    })?;
    let [x, y, z] = force;
    Ok((
        [divide(x, area)?, divide(y, area)?, divide(z, area)?],
        point,
    ))
}

impl VoxelMaterialState {
    pub(in crate::voxel_material) fn cut_wall_samples(
        &self,
    ) -> impl Iterator<Item = Result<(&CutCellWall, [f64; 3], WallSample), VoxelMaterialError>>
    {
        self.cut_cell_geometry().into_iter().flat_map(move |cut| {
            cut.walls().iter().map(move |wall| {
                let (shear, point) = endpoint_shear(self, cut, wall)?;
                let point = match point {
                    Some(point) => point,
                    None => {
                        let area = patch_area(wall)?;
                        WallSample::full(sample(cut, wall, wall.area_vector_m2.map(|v| v / area))?)
                    }
                };
                Ok((wall, shear, point))
            })
        })
    }

    /// Instantaneous tangential traction exerted by the fluid on each
    /// solid patch in world XYZ (Pa), in geometry order. No entries for
    /// grids without cut geometry. No pressure contribution is included.
    ///
    /// This samples the current velocity. The accepted interval load uses
    /// the intermediate velocity after advection and before viscosity.
    pub fn cut_wall_shear_pa(
        &self,
    ) -> impl Iterator<Item = Result<(&CutCellWall, [f64; 3]), VoxelMaterialError>> {
        self.cut_cell_geometry().into_iter().flat_map(move |cut| {
            cut.walls().iter().map(move |wall| {
                let (shear, _) = endpoint_shear(self, cut, wall)?;
                Ok((wall, shear))
            })
        })
    }
}

/// Area-weighted mean magnitude and the first patch attaining the largest
/// tangential traction. Position is the patch centroid in world coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CutWallShear {
    pub mean_magnitude_pa: f64,
    pub peak_magnitude_pa: f64,
    pub peak_centroid_m: [f64; 3],
    /// Spacing during this viscous update. Absent if all patches are
    /// inviscid or the summary is numerically unrepresentable.
    pub y_plus: Option<CutWallYPlus>,
}

/// Dimensionless wall spacing at the viscous stage, before projection.
/// Zero-viscosity patches are excluded. Mixed wall cells use effective
/// density and viscosity. The peak refers to the first maximum of y+,
/// which can occur at a different patch from the maximum shear stress.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CutWallYPlus {
    /// Area-weighted mean over the defined patches.
    pub mean: f64,
    pub peak: f64,
    pub peak_centroid_m: [f64; 3],
    pub peak_normal_distance_m: f64,
    pub peak_friction_velocity_m_s: f64,
    pub defined_area_m2: f64,
    pub total_area_m2: f64,
}

#[derive(Default)]
struct SpacingTotals {
    area: f64,
    weighted_sum: f64,
    peak: f64,
    centroid: [f64; 3],
    distance: f64,
    speed: f64,
    invalid: bool,
}

impl SpacingTotals {
    fn add(
        &mut self,
        state: &VoxelMaterialState,
        wall: &CutCellWall,
        area: f64,
        force_magnitude: f64,
        distance: f64,
    ) -> Result<(), VoxelMaterialError> {
        let stress = divide(force_magnitude, area)?;
        let (speed, Some(value)) = state.friction_and_spacing(wall, stress, distance)? else {
            return Ok(());
        };
        if self.area == 0. || value > self.peak {
            self.peak = value;
            self.centroid = wall.centroid_m;
            self.distance = distance;
            self.speed = speed;
        }
        self.area = checked(self.area + area)?;
        self.weighted_sum = checked(self.weighted_sum + multiply(value, area)?)?;
        Ok(())
    }

    fn report(&self, total_area_m2: f64) -> Option<CutWallYPlus> {
        if self.invalid || self.area == 0. {
            return None;
        }
        Some(CutWallYPlus {
            mean: divide(self.weighted_sum, self.area).ok()?,
            peak: self.peak,
            peak_centroid_m: self.centroid,
            peak_normal_distance_m: self.distance,
            peak_friction_velocity_m_s: self.speed,
            defined_area_m2: self.area,
            total_area_m2,
        })
    }
}

// Reduce while applying the existing stencil. Do not retain a per-patch
// array or feed diagnostic arithmetic back into the numerical update.
#[derive(Default)]
pub(super) struct ShearTotals {
    area: f64,
    sum_magnitudes: f64,
    peak: f64,
    centroid: [f64; 3],
    spacing: SpacingTotals,
}

impl ShearTotals {
    fn add(
        &mut self,
        state: &VoxelMaterialState,
        wall: &CutCellWall,
        area: f64,
        [x, y, z]: [f64; 3],
        sample: Option<WallSample>,
    ) {
        let magnitude = x.hypot(y).hypot(z);
        let stress = magnitude / area;
        if self.area == 0. || stress > self.peak {
            self.peak = stress;
            self.centroid = wall.centroid_m;
        }
        self.area += area;
        self.sum_magnitudes += magnitude;
        if let Some(point) = sample
            && !self.spacing.invalid
        {
            self.spacing.invalid = self
                .spacing
                .add(state, wall, area, magnitude, point.distance)
                .is_err();
        }
    }

    pub(super) fn report(&self) -> Option<CutWallShear> {
        if !(self.area > 0.
            && self.area.is_finite()
            && self.peak.is_finite()
            && self.sum_magnitudes.is_finite())
        {
            return None;
        }
        let mean_magnitude_pa = self.sum_magnitudes / self.area;
        mean_magnitude_pa.is_finite().then_some(CutWallShear {
            mean_magnitude_pa,
            peak_magnitude_pa: self.peak,
            peak_centroid_m: self.centroid,
            y_plus: self.spacing.report(self.area),
        })
    }
}

impl MaterialViscosityWorkspace {
    /// Dissipate the squared tangential speed |n × u|². Each component
    /// is one existing rank-one strain with at most four MAC samples.
    /// The same face interpolation and its transpose couple the wall
    /// reaction to the velocity update and its explicit stability bound.
    pub(super) fn cut_shear(
        &mut self,
        state: &VoxelMaterialState,
        cut: &crate::CutCellGeometry,
        wall: &crate::CutCellWall,
    ) -> Result<(), VoxelMaterialError> {
        let arm = std::array::from_fn(|d| wall.centroid_m[d] - cut.solid_centroid_m()[d]);
        let area = patch_area(wall)?;
        let mut force = [0.; 3];
        let sample = visit_terms(state, cut, wall, area, |dofs, stiffness, terms| {
            self.strain(state, dofs, stiffness)?;
            for &(axis, value) in terms {
                self.wall_reaction.apply(axis, value, arm)?;
                force[axis.index()] += value;
            }
            Ok(())
        })?;
        self.cut_shear_totals.add(state, wall, area, force, sample);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::solid_mask::OccupiedSolid;
    use crate::voxel_material::{MaterialPair, MaterialProperties};
    use crate::{CollisionMesh, GridGeometry, MeshPolicy};

    #[test]
    fn linear_shear_on_oblique_plane_gives_equal_opposite_face_and_wall_forces() {
        const LIMIT: usize = 8 << 20;
        let grid = GridGeometry::new([12; 3], [0.125; 3], [0.0; 3]).unwrap();
        let mesh = CollisionMesh::new(
            vec![
                [0.375; 3],
                [1.0, 0.375, 0.375],
                [0.375, 1.0, 0.375],
                [0.375, 0.375, 1.0],
            ],
            vec![[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]],
            MeshPolicy::ConvexSolid,
        )
        .unwrap();
        let cut = CutCellGeometry::from_convex_mesh(&grid, &mesh, LIMIT).unwrap();
        let material = MaterialProperties::new(1.0, 0.4).unwrap();
        let mut state = VoxelMaterialState::new_with_solid(
            grid.clone(),
            MaterialPair::new(material, material),
            &vec![1.0; grid.cell_len()],
            [false; 3],
            Some(OccupiedSolid::Cut(cut.clone())),
            LIMIT,
        )
        .unwrap();
        // u = (2,-2,0) times signed distance to x+y+z = 1.75.
        let gradient = [2.0, -2.0, 0.0];
        for axis in Axis::ALL {
            let d = axis.index();
            let [nx, ny, nz] = grid.face_counts(axis);
            for k in 0..nz {
                for j in 0..ny {
                    for i in 0..nx {
                        let p = [i, j, k];
                        let x = grid.face_position(axis, p).unwrap();
                        let distance = (x.iter().sum::<f64>() - 1.75) / 3_f64.sqrt();
                        state.velocity[d][grid.face_unchecked(axis, p)] = gradient[d] * distance;
                    }
                }
            }
        }
        let mut checked_patches = 0;
        for term in state.cut_wall_shear_estimates() {
            let estimate = term.unwrap();
            let (wall, traction) = (estimate.wall, estimate.matched_pa);
            if wall.area_vector_m2[0] > 0. {
                for d in 0..3 {
                    assert!((traction[d] - 0.4 * gradient[d]).abs() < 1e-12);
                    assert!((estimate.quadratic_pa.unwrap()[d] - 0.4 * gradient[d]).abs() < 1e-12);
                }
                checked_patches += 1;
            }
        }
        assert!(checked_patches > 1);
        let mut workspace = MaterialViscosityWorkspace::new(&grid, LIMIT).unwrap();
        for wall in cut
            .walls()
            .iter()
            .filter(|wall| wall.area_vector_m2[0] > 0.0)
        {
            workspace.cut_shear(&state, &cut, wall).unwrap();
        }
        let stats = workspace.cut_shear_totals.report().unwrap();
        let exact_magnitude = 0.4 * 8_f64.sqrt();
        assert!((stats.peak_magnitude_pa - exact_magnitude).abs() < 1e-12);
        assert!((stats.mean_magnitude_pa - exact_magnitude).abs() < 1e-12);
        assert!((stats.peak_centroid_m.iter().sum::<f64>() - 1.75).abs() < 1e-12);
        let area = 0.5 * 0.625_f64.powi(2) * 3_f64.sqrt();
        for (d, du) in gradient.into_iter().enumerate() {
            let expected = 0.4 * du * area;
            let force = workspace.wall_reaction.force_n[d];
            let applied_to_fluid = -workspace.ku[d].iter().sum::<f64>();
            assert!((expected - force).abs() < 1e-13);
            assert!((applied_to_fluid + force).abs() < 1e-13);
        }
    }

    // Inside the reentrant corner the smooth axial field has zero trace on
    // both walls. The exact traction varies linearly along each wall and is
    // independent of Z. This isolates the wall operator from time integration.
    #[cfg(not(target_arch = "wasm32"))]
    fn notch_shear(n: u64) -> (f64, f64, f64) {
        use crate::mesh_import::{MeshPlacement, import_mesh};
        const MU: f64 = 0.2;
        const INNER: f64 = 0.42;
        const WIDTH: f64 = 0.37;
        const LIMIT: usize = 256 << 20;
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("examples/scenes/cut-bracket.obj");
        let source = import_mesh(&path, MeshPlacement::default()).unwrap();
        let mesh = CollisionMesh::new(
            source.vertices,
            source.triangles,
            MeshPolicy::TwoSidedSurface,
        )
        .unwrap();
        let grid = GridGeometry::new([n; 3], [1. / n as f64; 3], [0.; 3]).unwrap();
        let cut = CutCellGeometry::from_closed_mesh(&grid, &mesh, LIMIT).unwrap();
        let fluid = MaterialProperties::new(1., MU).unwrap();
        let mut state = VoxelMaterialState::new_with_solid(
            grid.clone(),
            MaterialPair::new(fluid, fluid),
            &vec![1.; grid.cell_len()],
            [false; 3],
            Some(OccupiedSolid::Cut(cut.clone())),
            LIMIT,
        )
        .unwrap();
        let [nx, ny, nz] = grid.face_counts(Axis::Z);
        for z in 0..nz {
            for y in 0..ny {
                for x in 0..nx {
                    let p = [x, y, z];
                    if state.face_active(Axis::Z, p) {
                        let [px, py, _] = grid.face_position(Axis::Z, p).unwrap();
                        state.velocity[2][grid.face_unchecked(Axis::Z, p)] =
                            4. * (px - INNER).max(0.) * (py - INNER).max(0.);
                    }
                }
            }
        }
        let mut workspace = MaterialViscosityWorkspace::new(&grid, LIMIT).unwrap();
        let mut total_area = [0.; 2];
        let mut integral = 0.;
        let mut squared = 0.;
        let mut worst = 0_f64;
        let mut count = 0;
        let mut fit_squared = 0.;
        let mut fit_area = 0.;
        let mut fit_worst = 0_f64;
        for term in state.cut_wall_shear_estimates() {
            let estimate = term.unwrap();
            let (wall, tau) = (estimate.wall, estimate.matched_pa);
            count += 1;
            for (d, accumulated_area) in total_area.iter_mut().enumerate() {
                if wall.area_vector_m2[d] <= 0. || (wall.centroid_m[d] - INNER).abs() > 1e-10 {
                    continue;
                }
                let area = wall.area_vector_m2[d];
                let exact = MU * 4. * (wall.centroid_m[1 - d] - INNER);
                assert!(tau[0].abs() < 1e-13 && tau[1].abs() < 1e-13);
                *accumulated_area += area;
                integral += tau[2] * area;
                let error = (tau[2] - exact) / (MU * 4. * WIDTH);
                if let Some(fit) = estimate.quadratic_pa {
                    let fit_error = (fit[2] - exact) / (MU * 4. * WIDTH);
                    fit_squared += area * fit_error.powi(2);
                    fit_area += area;
                    fit_worst = fit_worst.max(fit_error.abs());
                }
                squared += area * error * error;
                worst = worst.max(error.abs());
                workspace.cut_shear(&state, &cut, wall).unwrap();
            }
        }
        assert_eq!(count, cut.walls().len());
        for area in total_area {
            assert!((area - WIDTH * 0.44).abs() < 1e-12);
        }
        let rms = (squared / (2. * WIDTH * 0.44)).sqrt();
        let expected = 4. * MU * WIDTH.powi(2) * 0.44;
        let force_error = (integral / expected - 1.).abs();
        assert!((workspace.wall_reaction.force_n[2] - integral).abs() < 1e-12);
        assert!((workspace.ku[2].iter().sum::<f64>() - integral).abs() < 1e-12);
        let fit_rms = (fit_squared / fit_area).sqrt();
        eprintln!("NOTCH FIT {n} rms={fit_rms:.6e} maximum={fit_worst:.6e} area={fit_area:.8}");
        assert!((fit_area - 2. * WIDTH * 0.44).abs() < 1e-12);
        assert!(fit_rms < rms);
        eprintln!("NOTCH {n} rms={rms:.6e} maximum={worst:.6e} force_error={force_error:.6e}");
        (rms, worst, force_error)
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn reentrant_shear_refines_on_the_example_bracket() {
        let errors = [12, 24, 48].map(notch_shear);
        for pair in errors.windows(2) {
            assert!(pair[1].0 < 0.5 * pair[0].0);
            assert!(pair[1].1 < 0.6 * pair[0].1);
            assert!(pair[1].2 < 0.35 * pair[0].2);
        }
        assert!(errors[2].0 < 0.02 && errors[2].1 < 0.1);
        assert!(errors[2].2 < 0.01);
    }
}
