//! Diagonal wet mass and flux on sealed, axis-aligned cut geometries.
use super::{MaterialProjectionWorkspace, PressureData, ProjectedVelocity};
use crate::voxel_material::{
    VoxelMaterialError as Error, VoxelMaterialState as State, capacity, check_limit, checked,
    coordinate, divide, faces, multiply, payload, sum_checked,
};
use crate::{Axis, CutCellGeometry, CutCellWall, PressureSettings};

/// Experimental normal velocity weights for [MaterialProjectionWorkspace::project_cut_weighted].
///
/// On a free face of area A with normal spacing h the stored velocity v
/// carries momentum with mass ρ A h T. The physical aperture speed is
/// u = T v. Its volume flux is A u and the pressure force conjugate to v
/// is −T A Δp. A linear pressure gradient balances a uniform acceleration
/// applied to v. Before projection the physical acceleration differs by T.
///
/// Used for isolated pressure comparisons and experimental unsteady Stokes
/// flow. Ordinary voxel steps retain the original momentum convention.
#[derive(Debug)]
pub struct CutPressureWeights<'a> {
    cut: &'a CutCellGeometry,
    scale: [Vec<f64>; 3],
    allocated_bytes: usize,
}

impl<'a> CutPressureWeights<'a> {
    /// Distribute the wet volume and its first normal moment over `links`
    /// successive interior faces from each axis-aligned wall. The minimum
    /// is three links. All affected apertures must be open and wide enough
    /// for the contributing patch. A stencil cannot reach the outer box.
    ///
    /// The byte limit covers the three new scale arrays including actual
    /// capacities. The borrowed cut geometry and the pressure workspace
    /// have separate memory budgets.
    pub fn new(cut: &'a CutCellGeometry, links: usize, limit: usize) -> Result<Self, Error> {
        let grid = cut.geometry();
        if links < 3 || grid.counts().iter().all(|&n| links > n) {
            return Err(Error::InvalidSettings);
        }
        check_limit(payload(0, 1, grid)?, limit)?;
        let mut scale = faces(grid)?;
        let allocated_bytes = capacity(scale.iter())?;
        check_limit(allocated_bytes, limit)?;
        for field in &mut scale {
            field.fill(1.);
        }
        for wall in cut.walls() {
            add_patch(cut, wall, links, &mut scale)?;
        }
        if scale.iter().flatten().any(|&t| !t.is_normal() || t <= 0.) {
            return Err(Error::UnsupportedPressureBalance);
        }
        Ok(Self {
            cut,
            scale,
            allocated_bytes,
        })
    }

    /// Dimensionless factors T in MAC face order. Exterior and blocked
    /// faces keep unit scale and their prescribed zero speed.
    pub fn scale(&self, axis: Axis) -> &[f64] {
        &self.scale[axis.index()]
    }

    /// Heap payload of the owned face arrays.
    pub fn allocated_bytes(&self) -> usize {
        self.allocated_bytes
    }

    /// Total pressure force from the fluid on the part in N, in world XYZ.
    /// Use cell pressures in Pa from the sealed weighted projection. The
    /// ordinary surface estimates remain available separately through
    /// [State::cut_pressure_balance_for]. Its `applied_n` assumes the
    /// standard staggered masses, so it cannot give this reaction.
    ///
    /// Integrate the wall-adjacent pressures and add the change in free
    /// pressure impulse per second due to the diagonal weights. All
    /// differences are invariant to a common pressure datum. No velocity
    /// or grid-sized scratch is needed.
    pub fn pressure_force_n(&self, pressure: &[f64]) -> Result<[f64; 3], Error> {
        let grid = self.cut.geometry();
        let wet = self.cut.fluid_volumes();
        if pressure.len() != wet.len() {
            return Err(Error::LengthMismatch);
        }
        for (&p, &v) in pressure.iter().zip(wet) {
            if v > 0. {
                checked(p)?;
            }
        }
        // Cut geometry requires a clear exterior layer. The first sample
        // is always wet, even if the solid spans an entire interior row.
        let datum = pressure[0];
        let mut force = [0.; 3];
        for axis in Axis::ALL {
            let d = axis.index();
            let wall = self
                .cut
                .walls()
                .iter()
                .filter(|w| w.area_vector_m2[d] != 0.)
                .map(|w| multiply(w.area_vector_m2[d], checked(datum - pressure[w.cell])?));
            // Ordinary aperture forces telescope to the wall integral
            // above. A jump dp contributes another (T - 1) A dp to the
            // solid, the opposite of its contribution on the fluid.
            let areas = self.cut.open_areas(axis);
            let [nx, ny, _] = grid.face_counts(axis);
            let extra = self
                .scale(axis)
                .iter()
                .enumerate()
                .filter(|&(_, &t)| t != 1.)
                .map(|(f, &t)| {
                    let mut point = [f % nx, f / nx % ny, f / (nx * ny)];
                    let hi = grid.cell_unchecked(point);
                    point[d] -= 1;
                    let lo = grid.cell_unchecked(point);
                    let jump = checked(pressure[hi] - pressure[lo])?;
                    multiply(multiply(t - 1., areas[f])?, jump)
                });
            force[d] = sum_checked(wall.chain(extra))?;
        }
        Ok(force)
    }
}

fn add_patch(
    cut: &CutCellGeometry,
    wall: &CutCellWall,
    links: usize,
    scale: &mut [Vec<f64>; 3],
) -> Result<(), Error> {
    let grid = cut.geometry();
    let mut normals = Axis::ALL
        .into_iter()
        .filter(|a| wall.area_vector_m2[a.index()] != 0.);
    let axis = normals.next().ok_or(Error::UnsupportedPressureBalance)?;
    if normals.next().is_some() {
        return Err(Error::UnsupportedPressureBalance);
    }
    let d = axis.index();
    let signed = wall.area_vector_m2[d];
    let mut face = coordinate(grid, wall.cell);
    let first = face[d] + usize::from(signed > 0.);
    let n = grid.counts()[d];
    if (signed > 0. && first + links > n) || (signed < 0. && first < links) {
        return Err(Error::UnsupportedPressureBalance);
    }
    let plane = divide(wall.centroid_m[d] - grid.origin()[d], grid.spacing()[d])?;
    let width = (first as f64 - plane) * signed.signum();
    if width <= 0. || width > 1. + 1e-11 {
        return Err(Error::UnsupportedPressureBalance);
    }
    let w = width.min(1.);
    let k = links as f64;
    // The minimum-norm solution is affine in distance along the column.
    // Σ g = w − 1/2, Σ i g = −w²/2 give the missing zeroth and first
    // moments relative to one open prism per link. Index i starts at zero.
    let deficit = w - 0.5;
    let centre = 0.5 * (k - 1.);
    let slope = (-0.5 * w * w - centre * deficit) * 12. / (k * (k * k - 1.));
    for i in 0..links {
        face[d] = if signed > 0. { first + i } else { first - i };
        let f = grid.face_unchecked(axis, face);
        let area = cut.open_areas(axis)[f];
        if area <= 0. || area < signed.abs() * (1. - 1e-10) {
            return Err(Error::UnsupportedPressureBalance);
        }
        let g = deficit / k + slope * (i as f64 - centre);
        scale[d][f] = checked(scale[d][f] + multiply(divide(signed.abs(), area)?, g)?)?;
    }
    Ok(())
}

impl MaterialProjectionWorkspace {
    /// Project physical aperture speeds using the diagonal wet pressure
    /// weights. The input and returned speeds are both in m/s. For a
    /// prescribed stored acceleration b, add T b Δt to the physical
    /// predictor using [CutPressureWeights::scale].
    ///
    /// The stored correction is −Δt Δp/(ρ h). In physical coordinates
    /// the correction gains a factor T, so the standard pressure operator
    /// can apply it by using effective face density ρ/T. The physical
    /// fluid density stays unchanged. Both CPU and CUDA use the same
    /// pressure and corrected-divergence gates as [Self::project].
    ///
    /// Requires the weights' stationary cut geometry, a single pure fluid,
    /// sealed nonperiodic ends and no refinement interfaces. This returns
    /// a candidate only and cannot advance the simulation.
    pub fn project_cut_weighted<'a>(
        &'a mut self,
        state: &State,
        weights: &CutPressureWeights<'_>,
        predictor: [&[f64]; 3],
        dt: f64,
        settings: PressureSettings,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<ProjectedVelocity<'a>, Error> {
        self.check_projection(state, &mut cancelled)?;
        let cut = state.cut_cell_geometry().ok_or(Error::GeometryMismatch)?;
        if !std::ptr::eq(cut, weights.cut) && cut != weights.cut {
            return Err(Error::GeometryMismatch);
        }
        if !state.open.is_empty() || state.periodic_axes().contains(&true) {
            return Err(Error::UnsupportedPressureBalance);
        }
        let rho = state.pressure_work_density()?;
        for axis in Axis::ALL {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            let field = &mut self.face_density[axis.index()];
            for (density, &scale) in field.iter_mut().zip(weights.scale(axis)) {
                *density = divide(rho, scale)?;
                if !(*density * self.grid.cell_volume()).is_normal() {
                    return Err(Error::ArithmeticFailure);
                }
            }
        }
        self.project_with_densities(
            state,
            predictor,
            dt,
            settings,
            PressureData::Physical,
            cancelled,
        )
    }
}
