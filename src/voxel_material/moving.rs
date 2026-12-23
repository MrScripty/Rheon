//! World-frame transport across successive rigid cut geometries.
pub(super) mod fragments;
mod pose;

/// Independent pressure and material in one wet control of a voxel.
/// A pocket can contain several controls connected by real apertures.
/// Part numbers are local to the accepted pose and can have gaps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FluidFragment {
    pub cell: usize,
    pub part: usize,
    pub volume_m3: f64,
    pub centroid_m: [f64; 3],
    pub liquid_fraction: f64,
    /// Tagged gas volume divided by the open volume of this control.
    pub tagged_gas_fraction: Option<f64>,
    pub pressure_pa: Option<f64>,
}

/// One Cartesian opening incident on a split voxel. Positive speed
/// points along the coordinate axis from the low cell to the high cell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FragmentAperture {
    pub axis: crate::Axis,
    pub face: usize,
    pub low: (usize, usize),
    pub high: (usize, usize),
    pub area_m2: f64,
    pub centroid_m: [f64; 3],
    pub velocity_m_s: f64,
}

/// A fluid connection inside one partitioned voxel. The cut plane is
/// fixed in grid coordinates over the accepted step. Positive velocity
/// points from the low control to the high control along `axis`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FragmentConnection {
    pub cell: usize,
    pub axis: crate::Axis,
    pub low_part: usize,
    pub high_part: usize,
    pub area_m2: f64,
    pub centroid_m: [f64; 3],
    pub velocity_m_s: f64,
}

use super::{RigidWallVelocity, VoxelMaterialError as Error, VoxelMaterialState as State, checked};
use crate::CutCellGeometry;

/// Indexed in the same order as the supplied meshes, including fixed
/// bodies. A missing owner must never inherit another body's speed.
#[derive(Clone, Copy)]
pub(super) struct Walls<'a>(pub &'a [RigidWallVelocity]);

impl Walls<'_> {
    pub fn single(self) -> Result<RigidWallVelocity, Error> {
        match self.0 {
            [wall] => Ok(*wall),
            _ => Err(Error::InvalidSolidMotion),
        }
    }

    pub fn get(self, id: Option<usize>) -> Result<RigidWallVelocity, Error> {
        id.and_then(|i| self.0.get(i))
            .copied()
            .ok_or(Error::GeometryMismatch)
    }

    pub fn stationary(self) -> bool {
        self.0
            .iter()
            .all(|w| w.translation_m_s == [0.; 3] && w.angular_velocity_rad_s == [0.; 3])
    }

    pub fn validate(self, state: &State) -> Result<&CutCellGeometry, Error> {
        let cut = state.cut_cell_geometry().ok_or(Error::GeometryMismatch)?;
        if self.0.len() != cut.body_count() {
            return Err(Error::InvalidSolidMotion);
        }
        for wall in self.0 {
            wall.validate(state)?;
        }
        Ok(cut)
    }
}

/// Volume transport over one interval with a changing solid pose.
#[derive(Clone, Copy, Debug, Default)]
pub struct MovingTransportReport {
    /// Accepted water and gas volumes in m³.
    pub phase_volumes: [f64; 2],
    /// Absolute inventory errors after accounting for open faces, in m³.
    pub phase_errors_m3: [f64; 2],
    /// Permitted roundoff for each phase balance, in m³.
    pub phase_budgets_m3: [f64; 2],
    /// Transfers at exterior openings, indexed by `[axis][low/high]`.
    pub open_exchange: [[super::OpenExchange; 2]; 3],
    /// Cells uncovered during the interval, starting completely dry.
    pub new_fluid_cells: usize,
    /// Cells completely covered during the interval, starting wet.
    pub new_dry_cells: usize,
    /// Voxels requiring separate fluid controls at the end of the step.
    pub split_cells: usize,
    /// Maximum volume discrepancy in a separately balanced fluid fragment.
    pub max_fragment_error_m3: f64,
    /// Largest geometric conservation discrepancy in any cell in m³.
    pub max_volume_error_m3: f64,
    /// Largest local phase discrepancy including trace rounding, in m³.
    pub max_phase_error_m3: f64,
    /// Largest roundoff and projection correction to a volume rate.
    pub max_flux_correction_m3_s: f64,
    /// Largest incoming or outgoing volume divided by a full voxel volume.
    pub volume_courant: f64,
    /// Number of cells whose volume requires implicit phase transport.
    pub implicit_cells: usize,
    /// Iterations needed to resolve exchanges amongst those cells.
    pub phase_iterations: usize,
    /// Iterations for momentum exchange on small staggered controls.
    pub momentum_iterations: usize,
    /// Maximum discrepancy between dual mass change and net mass inflow in kg.
    pub dual_mass_error_kg: f64,
    /// Momentum of the fluid that a wall took up because no open face was
    /// near enough to receive it. Not part of the reported loads.
    pub wall_momentum_kg_m_s: [f64; 3],
}

/// Bound the whole path, including a rotation with coincident endpoints.
/// The velocity norm is convex in position so testing mesh vertices suffices.
pub(super) fn next_pose(
    cut: &CutCellGeometry,
    walls: Walls<'_>,
    dt: f64,
    limit: usize,
) -> Result<CutCellGeometry, Error> {
    if !dt.is_normal() || dt <= 0. {
        return Err(Error::InvalidTimeStep);
    }
    let h = cut
        .geometry()
        .spacing()
        .into_iter()
        .fold(f64::INFINITY, f64::min);
    let mut actual = 0_f64;
    for (i, wall) in walls.0.iter().enumerate() {
        let [x, y, z] = wall.translation_m_s;
        let translation = x.hypot(y).hypot(z);
        let [a, b, c] = wall.angular_velocity_rad_s;
        let mut rotation = 0_f64;
        for v in cut
            .body_source(i)
            .ok_or(Error::GeometryMismatch)?
            .vertices()
        {
            let [x, y, z] = std::array::from_fn(|d| v[d] - wall.pivot_m[d]);
            rotation = rotation.max(checked(
                (b * z - c * y).hypot(c * x - a * z).hypot(a * y - b * x),
            )?);
        }
        actual = actual.max(checked(dt * (translation + rotation) / h)?);
    }
    if actual > 0.5 {
        return Err(Error::Courant { actual, limit: 0.5 });
    }
    if walls.0.len() == 1 {
        pose::advance(cut, walls.0[0], dt, limit)
    } else if walls.stationary() {
        Ok(cut.clone())
    } else {
        pose::advance_bodies(cut, walls, dt, limit)
    }
}
