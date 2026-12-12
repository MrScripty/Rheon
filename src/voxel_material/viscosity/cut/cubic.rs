//! Experimental endpoint diagnostic for smooth, axis-aligned wall segments.
use super::{
    Axis, CutCellGeometry, CutCellWall, Sample, VoxelMaterialError as Error,
    VoxelMaterialState as State, checked, coordinate, divide, endpoint_shear, multiply,
};

/// Tangential traction from a no-slip cubic through three full fluid layers.
/// This estimate can amplify oscillations in the computed velocities.
#[derive(Debug, Clone, Copy)]
pub struct CubicWallShear {
    /// Tangential fluid traction on the wall, in world XYZ.
    pub shear_pa: [f64; 3],
    /// Distance along the outward normal from the patch to the first layer.
    pub normal_distance_m: f64,
    /// Worst absolute velocity error gain relative to a single secant
    /// over the same distance, assuming equal error bounds on each face.
    /// Dimensionless. Actual error also depends on the velocity field.
    pub noise_gain: f64,
}

/// Two instantaneous estimates on the same cut patch in geometry order.
#[derive(Debug, Clone, Copy)]
pub struct CutWallCubicEstimate<'a> {
    pub wall: &'a CutCellWall,
    /// The momentum operator evaluated at the endpoint.
    pub matched_pa: [f64; 3],
    /// Absent when geometry, material or conditioning checks fail.
    pub cubic: Option<CubicWallShear>,
}

impl State {
    /// Experimental postprocessing of stationary, axis-aligned planar walls.
    /// The cubic requires three visible full layers and matching positive
    /// viscosity across a local planar neighbourhood. Missing support leaves
    /// the matched estimate available. Sampling and arithmetic errors are
    /// propagated. Grids without cut geometry return an empty iterator.
    /// This does not alter applied shear, y+ or interval loads.
    pub fn cut_wall_cubic_estimates(
        &self,
    ) -> impl Iterator<Item = Result<CutWallCubicEstimate<'_>, Error>> {
        self.cut_cell_geometry().into_iter().flat_map(move |cut| {
            cut.walls().iter().map(move |wall| {
                let (matched_pa, sample) = endpoint_shear(self, cut, wall)?;
                Ok(CutWallCubicEstimate {
                    wall,
                    matched_pa,
                    cubic: match sample {
                        Some(point) => estimate(self, cut, wall, point.anchor)?,
                        None => None,
                    },
                })
            })
        })
    }
}

// Relative to u0/d, the no-slip derivative uses the three Lagrange
// weights below. Interpolate u(s)/s at 0 from s/h = r, r+1 and r+2.
fn weights(r: f64) -> [f64; 3] {
    [
        (r + 1.) * (r + 2.) / 2.,
        -r * r * (r + 2.) / (r + 1.),
        r * r * (r + 1.) / (2. * (r + 2.)),
    ]
}

struct Stencil {
    normal: usize,
    step: isize,
    first: [usize; 3],
    // Offset from the cell centre in units of local grid spacing.
    offset: [f64; 3],
    mu: f64,
}

impl Stencil {
    fn supported(
        state: &State,
        cut: &CutCellGeometry,
        wall: &CutCellWall,
        first: [usize; 3],
    ) -> Option<Self> {
        if state.solid_frame().is_some() {
            return None;
        }
        let n = wall.area_vector_m2.iter().position(|&v| v != 0.)?;
        let a = (n + 1) % 3;
        let b = (n + 2) % 3;
        if wall.area_vector_m2[a] != 0. || wall.area_vector_m2[b] != 0. {
            return None;
        }
        let step = if wall.area_vector_m2[n] > 0. { 1 } else { -1 };
        let grid = cut.geometry();
        let h = grid.spacing();
        let cell = coordinate(grid, wall.cell);
        if cell[a] != first[a] || cell[b] != first[b] {
            return None;
        }
        let center = grid.cell_position(cell)?;
        let offset = std::array::from_fn(|i| (wall.centroid_m[i] - center[i]) / h[i]);
        // Reject unresolved coordinates. Clamp only roundoff at cell edges.
        let tol = 1e-9;
        if (0..3).any(|i| {
            center[i].abs() * 32. * f64::EPSILON > tol * h[i] || offset[i].abs() > 0.5 + tol
        }) {
            return None;
        }
        let mu = state.materials.viscosity(state.liquid_fraction[wall.cell]);
        let same_fluid = |i: usize| {
            (state.materials.viscosity(state.liquid_fraction[i]) - mu).abs()
                <= 32. * f64::EPSILON * mu
        };
        // Check the support of both tangential components. At the wall
        // require the same cut depth, a closed back face and a physical
        // surface at each projected centre. This excludes nearby edges.
        let wet = 0.5 - step as f64 * offset[n];
        for da in -1..=1 {
            for db in -1..=1 {
                let mut q = cell;
                q[a] = q[a].checked_add_signed(da)?;
                q[b] = q[b].checked_add_signed(db)?;
                let i = grid.cell_index(q)?;
                let mut back = q;
                back[n] += usize::from(step < 0);
                let axis = Axis::ALL[n];
                let mut foot = grid.cell_position(q)?;
                foot[n] = wall.centroid_m[n];
                if !same_fluid(i)
                    || (cut.fluid_volumes()[i] / grid.cell_volume() - wet).abs() > tol
                    || cut.open_areas(axis)[grid.face_index(axis, back)?] != 0.
                    || cut.source_mesh().nearest_surface_sq(foot, f64::INFINITY)
                        > (tol * h[n]).powi(2)
                {
                    return None;
                }
                for j in 0..3 {
                    q[n] = first[n].checked_add_signed(step * j)?;
                    let i = grid.cell_index(q)?;
                    if !same_fluid(i) || cut.fluid_volumes()[i] != grid.cell_volume() {
                        return None;
                    }
                }
            }
        }
        Some(Self {
            normal: n,
            step,
            first,
            offset,
            mu,
        })
    }

    // Interpolate the staggered component at the patch's tangential
    // coordinates in each plane. All eight neighbouring columns and the
    // central column were checked above. Never extrapolate across a seam.
    fn layer_speed(
        &self,
        state: &State,
        cut: &CutCellGeometry,
        wall: &CutCellWall,
        axis: Axis,
        layer: isize,
    ) -> Result<Option<f64>, Error> {
        let n = self.normal;
        let d = axis.index();
        let other = 3 - d - n;
        let along = (0.5 + self.offset[d]).clamp(0., 1.);
        let across = self.offset[other].abs().min(0.5);
        let direction = if self.offset[other] < 0. { -1 } else { 1 };
        let grid = cut.geometry();
        let mut speed = 0.;
        for (row, wy) in [(0, 1. - across), (direction, across)] {
            for (side, wx) in [(0, 1. - along), (1, along)] {
                if wx == 0. || wy == 0. {
                    continue;
                }
                let mut p = self.first;
                p[n] = p[n]
                    .checked_add_signed(self.step * layer)
                    .ok_or(Error::GeometryMismatch)?;
                p[d] += side;
                p[other] = p[other]
                    .checked_add_signed(row)
                    .ok_or(Error::GeometryMismatch)?;
                let point = grid.face_position(axis, p).ok_or(Error::GeometryMismatch)?;
                let gap = self.step as f64 * (point[n] - wall.centroid_m[n]);
                if !state.face_active(axis, p)
                    || !cut
                        .source_mesh()
                        .visible_from_wall(wall.centroid_m, point, gap)
                {
                    return Ok(None);
                }
                let u = state.velocity[d][grid.face_unchecked(axis, p)];
                speed = checked(speed + multiply(multiply(wx, wy)?, u)?)?;
            }
        }
        Ok(Some(speed))
    }
}

pub(super) fn estimate(
    state: &State,
    cut: &CutCellGeometry,
    wall: &CutCellWall,
    (first, distance): Sample,
) -> Result<Option<CubicWallShear>, Error> {
    let Some(stencil) = Stencil::supported(state, cut, wall, first) else {
        return Ok(None);
    };
    let r = divide(distance, cut.geometry().spacing()[stencil.normal])?;
    if !(0.5 - 1e-9..=1.5 + 1e-9).contains(&r) {
        return Ok(None);
    }
    let weights = weights(r);
    let noise_gain = weights.into_iter().map(f64::abs).sum::<f64>();
    // The one-layer geometry bounds the sum of absolute weights by
    // 8.329. Keep the sensitivity gate explicit if sampling changes.
    if noise_gain > 8.33 {
        return Ok(None);
    }
    let mut shear_pa = [0.; 3];
    for axis in Axis::ALL {
        let d = axis.index();
        if d != stencil.normal {
            let mut change = 0.;
            for (layer, w) in weights.into_iter().enumerate() {
                let Some(speed) = stencil.layer_speed(state, cut, wall, axis, layer as isize)?
                else {
                    return Ok(None);
                };
                change = checked(change + multiply(w, speed)?)?;
            }
            shear_pa[d] = multiply(stencil.mu, divide(change, distance)?)?;
        }
    }
    Ok(Some(CubicWallShear {
        shear_pa,
        normal_distance_m: distance,
        noise_gain,
    }))
}
