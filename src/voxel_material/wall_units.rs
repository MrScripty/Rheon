//! Wall geometry and near-wall resolution at the current state.
use super::{
    RefinedCutCells, VoxelMaterialError as Error, VoxelMaterialState as State, allocate, capacity,
    check_limit, checked, coordinate, divide, multiply, payload,
};
use crate::{CutCellWall, GridGeometry};

/// Velocity stencil used for the patch's viscous load and wall units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CutWallStencil {
    /// Original full-cell sample, also used on unsupported patches.
    FullCell,
    /// Weighted cut and full cell velocities on a plane inside a cell.
    PlanarBlend { cut_weight: f64 },
    /// Two full wet layers at a grid-aligned plane.
    PlanarExtrapolation,
}

/// Endpoint properties of a stationary cut-wall patch. Friction velocity
/// and dimensionless spacing use density and viscosity mixed by the fluid
/// fractions in the wall cell. These are effective properties in mixed cells.
#[derive(Debug)]
pub struct CutWallUnits<'a> {
    pub wall: &'a CutCellWall,
    /// Tangential fluid traction on the wall in world coordinates.
    pub shear_pa: [f64; 3],
    /// Full wet cell anchoring the velocity sample.
    pub sample_cell: [usize; 3],
    /// Anchor centre to patch plane along the outward wall normal.
    pub sample_distance_m: f64,
    pub stencil: CutWallStencil,
    /// Effective normal distance used for wall units, accounting for blending.
    pub normal_distance_m: f64,
    /// Square root of the shear magnitude divided by wall-cell density.
    pub friction_velocity_m_s: f64,
    /// Dimensionless spacing at this sample. Absent for zero viscosity.
    pub y_plus: Option<f64>,
}

/// Unsigned distance from wet cell centres to the nearest physical no-slip
/// surface, including periodic images. Recompute when the grid or walls change.
#[derive(Debug)]
pub struct WallDistances {
    grid: GridGeometry,
    metres: Vec<f64>,
}

impl WallDistances {
    /// Sampling grid, including world origin and spacing.
    pub fn geometry(&self) -> &GridGeometry {
        &self.grid
    }

    /// None for dry cells and out-of-grid coordinates. A partially wet
    /// cell's centre can lie inside the solid or on the surface.
    pub fn distance_m(&self, cell: [usize; 3]) -> Option<f64> {
        let value = self.metres[self.grid.cell_index(cell)?];
        (value >= 0.).then_some(value)
    }

    /// Managed payload of the returned field, in bytes.
    pub fn allocated_bytes(&self) -> usize {
        self.metres.capacity() * size_of::<f64>()
    }
}

impl State {
    pub(super) fn friction_and_spacing(
        &self,
        wall: &CutCellWall,
        magnitude: f64,
        normal_distance_m: f64,
    ) -> Result<(f64, Option<f64>), Error> {
        let fraction = self.liquid_fraction[wall.cell];
        let rho = self.materials.density(fraction);
        let mu = self.materials.viscosity(fraction);
        let friction_velocity_m_s = divide(magnitude, rho)?.sqrt();
        let y_plus = if mu == 0. {
            None
        } else {
            Some(divide(
                multiply(normal_distance_m, friction_velocity_m_s)?,
                divide(mu, rho)?,
            )?)
        };
        Ok((friction_velocity_m_s, y_plus))
    }

    /// Endpoint wall units using the same traction as
    /// [`Self::cut_wall_shear_pa`]. No entries without cut geometry.
    /// Individual samples can fail when no visible full cell is available
    /// or the arithmetic is unrepresentable.
    pub fn cut_wall_units(&self) -> impl Iterator<Item = Result<CutWallUnits<'_>, Error>> {
        self.cut_wall_samples().map(move |term| {
            let (wall, shear_pa, sample) = term?;
            let (sample_cell, sample_distance_m) = sample.anchor;
            let normal_distance_m = sample.distance;
            let [x, y, z] = shear_pa;
            let magnitude = checked(x.hypot(y).hypot(z))?;
            let (friction_velocity_m_s, y_plus) =
                self.friction_and_spacing(wall, magnitude, normal_distance_m)?;
            Ok(CutWallUnits {
                wall,
                shear_pa,
                sample_cell,
                sample_distance_m,
                stencil: sample.stencil,
                normal_distance_m,
                friction_velocity_m_s,
                y_plus,
            })
        })
    }

    /// Build a field for a cut mesh on a physical domain. For a partial
    /// refined grid use [`RefinedCutCells::fine_wall_distances`] to include
    /// the complete domain's physical wall and periodic conditions.
    /// The limit covers one new f64 array. Failure or cancellation discards
    /// it without changing the simulation.
    pub fn wall_distances(
        &self,
        limit_bytes: usize,
        cancelled: impl FnMut() -> bool,
    ) -> Result<WallDistances, Error> {
        if self.refinement_axes().contains(&true) {
            return Err(Error::UnsupportedWallRefinement);
        }
        distances(self, self, limit_bytes, cancelled)
    }
}

impl RefinedCutCells {
    /// Sample physical wall distances on the current fine grid. The coarse
    /// domain supplies periodic lengths and exterior no-slip boundaries.
    /// Artificial refinement planes contribute no walls. Payload and
    /// cancellation follow [`VoxelMaterialState::wall_distances`](crate::voxel_material::VoxelMaterialState::wall_distances).
    pub fn fine_wall_distances(
        &self,
        limit_bytes: usize,
        cancelled: impl FnMut() -> bool,
    ) -> Result<WallDistances, Error> {
        distances(self.fine(), self.coarse(), limit_bytes, cancelled)
    }
}

fn distances(
    state: &State,
    domain: &State,
    limit: usize,
    mut cancelled: impl FnMut() -> bool,
) -> Result<WallDistances, Error> {
    let cut = state
        .cut_cell_geometry()
        .ok_or(Error::IncompatibleSolidGeometry)?;
    let mesh = cut.source_mesh();
    let grid = state.geometry();
    check_limit(payload(1, 0, grid)?, limit)?;
    if cancelled() {
        return Err(Error::Cancelled);
    }
    let mut metres = allocate(grid.cell_len())?;
    check_limit(capacity([&metres].into_iter())?, limit)?;
    let outer = domain.geometry();
    let origin = outer.origin();
    let upper = outer.upper();
    let periods = outer.counts().map(|n| n as f64);
    let lengths: [f64; 3] = std::array::from_fn(|d| periods[d] * outer.spacing()[d]);
    let walls = domain.no_slip_walls().0;
    let mut periodic = 0;
    for (d, enabled) in domain.periodic_axes().into_iter().enumerate() {
        if enabled {
            periodic |= 1 << d;
        }
    }
    for (i, value) in metres.iter_mut().enumerate() {
        if i % 256 == 0 && cancelled() {
            return Err(Error::Cancelled);
        }
        if cut.fluid_volumes()[i] == 0. {
            *value = -1.;
            continue;
        }
        let point = grid
            .cell_position(coordinate(grid, i))
            .ok_or(Error::GeometryMismatch)?;
        let mut best = f64::INFINITY;
        let mut image = point;
        for d in 0..3 {
            if walls[d][0] {
                best = best.min((point[d] - origin[d]).powi(2));
            }
            if walls[d][1] {
                best = best.min((upper[d] - point[d]).powi(2));
            }
            // The mesh is fully inside the domain. For a point in the
            // lower half, only its positive translation can be closer
            // along this periodic axis. Reverse this in the upper half.
            if periodic & (1 << d) != 0 {
                image[d] = checked(
                    point[d]
                        + if point[d] - origin[d] < 0.5 * lengths[d] {
                            lengths[d]
                        } else {
                            -lengths[d]
                        },
                )?;
            }
        }
        for mask in 0..=periodic {
            if mask & !periodic != 0 {
                continue;
            }
            let p = std::array::from_fn(|d| {
                if mask & (1 << d) == 0 {
                    point[d]
                } else {
                    image[d]
                }
            });
            best = mesh.nearest_surface_sq(p, best);
        }
        *value = checked(best.sqrt())?;
    }
    if cancelled() {
        return Err(Error::Cancelled);
    }
    Ok(WallDistances {
        grid: grid.clone(),
        metres,
    })
}
