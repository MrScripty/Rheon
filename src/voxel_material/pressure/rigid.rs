//! Instantaneous normal flux at a rigid wall on a fixed Cartesian grid.
use super::{MaterialProjectionWorkspace, PressureData, ProjectedVelocity};
use crate::voxel_material::{
    VoxelMaterialError as Error, VoxelMaterialState as State, checked, coordinate, divide,
    moving::Walls, multiply, roundoff, sum,
};
use crate::{Axis, CutCellGeometry, CutCellWall, OperatorError, PressureSettings};

/// Rigid-body velocity in world coordinates at one instant.
/// The velocity at x equals the pivot velocity plus ω × (x − pivot).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RigidWallVelocity {
    /// Velocity of the pivot in m/s.
    pub translation_m_s: [f64; 3],
    /// Right-handed angular velocity vector in rad/s.
    pub angular_velocity_rad_s: [f64; 3],
    /// Point about which the angular motion is specified, in metres.
    pub pivot_m: [f64; 3],
}

pub(super) enum WallTerm {
    PressureRhs { dt: f64 },
    FluxBalance,
    Divergence,
}

impl MaterialProjectionWorkspace {
    /// Project a world-frame velocity predictor at one fixed pose of a moving
    /// cut mesh. Each patch contributes its prescribed normal volume
    /// flux to the adjoining cell. Fully blocked Cartesian faces retain
    /// zero stored velocity. The predictor and exterior data follow
    /// [Self::project].
    ///
    /// For each wet cell, the pressure RHS and the reported divergence use
    /// net outgoing open-face flux **minus** the volume rate displaced by
    /// the solid. The latter is exact for affine rigid velocity on each
    /// planar patch. The divergence is per wet volume, in inverse seconds.
    /// The pressure interval `dt` sets the impulse scale. This operation
    /// neither advances the geometry nor transports either phase. It does
    /// not impose tangential wall stress.
    ///
    /// Requires cut geometry ([Error::GeometryMismatch] otherwise) on a
    /// stationary, unrefined grid. An extruded periodic prism may only
    /// rotate about its span direction. Motion and pivot components must
    /// be zero or normal finite numbers. Invalid motion returns
    /// [Error::InvalidSolidMotion].
    /// The borrowed result uses the ordinary workspace. Cancellation
    /// and failure leave the input unchanged.
    pub fn project_rigid_wall<'a>(
        &'a mut self,
        state: &State,
        predictor: [&[f64]; 3],
        wall: RigidWallVelocity,
        dt: f64,
        settings: PressureSettings,
        cancelled: impl FnMut() -> bool,
    ) -> Result<ProjectedVelocity<'a>, Error> {
        self.project_rigid_walls(state, predictor, &[wall], dt, settings, cancelled)
    }

    /// Project at one pose with one velocity per body in the order used
    /// by [CutCellGeometry::from_closed_bodies]. All sources contribute
    /// to the same pressure solve. See [Self::project_rigid_wall].
    pub fn project_rigid_walls<'a>(
        &'a mut self,
        state: &State,
        predictor: [&[f64]; 3],
        walls: &[RigidWallVelocity],
        dt: f64,
        settings: PressureSettings,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<ProjectedVelocity<'a>, Error> {
        let wall = Walls(walls);
        self.check_projection(state, &mut cancelled)?;
        if state.stretch.is_some() {
            return Err(Error::UnsupportedCutCellPhysics);
        }
        if !dt.is_finite() || dt <= 0. {
            return Err(OperatorError::InvalidTimeStep.into());
        }
        wall.validate(state)?;
        let data = if wall.stationary() {
            PressureData::Physical
        } else {
            PressureData::Rigid {
                wall,
                homogeneous: false,
            }
        };
        self.assemble_face_densities(state)?;
        self.project_with_densities(state, predictor, dt, settings, data, cancelled)
    }

    /// Make the initial velocity compatible with the moving wall without
    /// advancing physical time. A unit interval scales the discarded pressure
    /// impulse. Actual end pressures first act in the physical timestep.
    pub(in crate::voxel_material) fn initialize_rigid_wall(
        &mut self,
        state: &State,
        predictor: [&[f64]; 3],
        wall: Walls<'_>,
        settings: PressureSettings,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<ProjectedVelocity<'_>, Error> {
        self.check_projection(state, &mut cancelled)?;
        if state.stretch.is_some() {
            return Err(Error::UnsupportedCutCellPhysics);
        }
        wall.validate(state)?;
        self.assemble_face_densities(state)?;
        let data = PressureData::Rigid {
            wall,
            homogeneous: true,
        };
        self.project_with_densities(state, predictor, 1., settings, data, cancelled)
    }
}

impl RigidWallVelocity {
    /// No displacement or rotation during this interval.
    pub const STATIONARY: Self = Self {
        translation_m_s: [0.; 3],
        angular_velocity_rad_s: [0.; 3],
        pivot_m: [0.; 3],
    };

    pub(in crate::voxel_material) fn is_still(&self) -> bool {
        self.translation_m_s == [0.; 3] && self.angular_velocity_rad_s == [0.; 3]
    }

    pub(in crate::voxel_material) fn at(mut self, t: f64) -> Result<Self, Error> {
        for (pivot, v) in self.pivot_m.iter_mut().zip(self.translation_m_s) {
            *pivot = checked(*pivot + multiply(t, v)?)?;
        }
        Ok(self)
    }

    pub(in crate::voxel_material) fn validate(
        self,
        state: &State,
    ) -> Result<&CutCellGeometry, Error> {
        let cut = state.cut_cell_geometry().ok_or(Error::GeometryMismatch)?;
        if state.solid_frame().is_some()
            || state.refinement_axes().contains(&true)
            || self
                .translation_m_s
                .iter()
                .chain(&self.angular_velocity_rad_s)
                .chain(&self.pivot_m)
                .any(|&v| v != 0. && !v.is_normal())
            || cut.spanning_axis().is_some_and(|span| {
                Axis::ALL
                    .into_iter()
                    .any(|axis| axis != span && self.angular_velocity_rad_s[axis.index()] != 0.)
            })
        {
            return Err(Error::InvalidSolidMotion);
        }
        Ok(cut)
    }

    pub(in crate::voxel_material) fn speed(self, d: usize, point: [f64; 3]) -> Result<f64, Error> {
        let omega = self.angular_velocity_rad_s;
        let a = (d + 1) % 3;
        let b = (d + 2) % 3;
        let r = |i: usize| point[i] - self.pivot_m[i];
        checked(self.translation_m_s[d] + (multiply(omega[a], r(b))? - multiply(omega[b], r(a))?))
    }

    // Components of the outward solid flux in m³/s. A planar patch
    // integrates this affine velocity exactly at its centroid.
    fn flux(self, wall: &CutCellWall) -> Result<[f64; 3], Error> {
        let mut result = [0.; 3];
        for (d, entry) in result.iter_mut().enumerate() {
            let speed = self.speed(d, wall.centroid_m)?;
            *entry = multiply(speed, wall.area_vector_m2[d])?;
        }
        Ok(result)
    }
}

impl Walls<'_> {
    // For an open solve the cell source adds to the prescribed end data.
    // For the final divergence gate subtract the same exact displacement
    // from the measured face flux, independently of RHS assembly.
    pub(super) fn add_displacement(
        self,
        state: &State,
        out: &mut [f64],
        term: WallTerm,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<(), Error> {
        let cut = state.cut_cell_geometry().ok_or(Error::GeometryMismatch)?;
        for (i, wall) in cut.walls().iter().enumerate() {
            if i % 1024 == 0 && cancelled() {
                return Err(Error::Cancelled);
            }
            let source = sum(self.get(cut.wall_body(i))?.flux(wall)?.into_iter())?;
            let divisor = match term {
                WallTerm::PressureRhs { dt } => dt,
                WallTerm::FluxBalance => 1.,
                WallTerm::Divergence => -cut.fluid_volumes()[wall.cell],
            };
            out[wall.cell] = checked(out[wall.cell] + divide(source, divisor)?)?;
        }
        Ok(())
    }

    // In a sealed tank the wall source must remain compatible even when
    // the predictor nearly satisfies the moving constraint. Write it as
    // the divergence of a shared solid flux. The d component of rigid
    // velocity is constant along d. Its integral B on the blocked area
    // obeys B_hi − B_lo = −Σ_patch u_wall,d A_patch,d and vanishes at a fully
    // open face. A line that starts inside of a solid, which then crosses
    // that wall of the tank, takes its first value from the first open face.
    // Without one its constant part has no effect. In a spanning prism the
    // axial term has zero divergence. Returns the total size of the rates at
    // the outer walls, whose sum vanishes only up to their rounding.
    pub(super) fn blocked_flux(
        self,
        cut: &CutCellGeometry,
        flux: &mut [Vec<f64>; 3],
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<f64, Error> {
        let grid = cut.geometry();
        let h = grid.spacing();
        for field in &mut *flux {
            field.fill(0.);
        }
        for (i, wall) in cut.walls().iter().enumerate() {
            if i % 1024 == 0 && cancelled() {
                return Err(Error::Cancelled);
            }
            let p = coordinate(grid, wall.cell);
            let rate = self.get(cut.wall_body(i))?.flux(wall)?;
            for axis in Axis::ALL {
                let d = axis.index();
                let mut hi = p;
                hi[d] += 1;
                let value = &mut flux[d][grid.face_unchecked(axis, hi)];
                *value = checked(*value - rate[d])?;
            }
        }
        for axis in Axis::ALL {
            let d = axis.index();
            if !cut.crossed()[d][0] {
                continue;
            }
            if cancelled() {
                return Err(Error::Cancelled);
            }
            let full = h[(d + 1) % 3] * h[(d + 2) % 3];
            let count = grid.counts()[d];
            for start in crate::periodic::lower_plane(grid, d) {
                let face = |n: usize| {
                    let mut p = start;
                    p[d] = n;
                    grid.face_unchecked(axis, p)
                };
                let open = |n: usize| cut.open_areas(axis)[face(n)] == full;
                let Some(first) = (0..=count).find(|&n| open(n)) else {
                    continue;
                };
                let gained = sum((1..=first).map(|n| flux[d][face(n)]))?;
                flux[d][face(0)] = -gained;
            }
        }
        for cell in 0..grid.cell_len() {
            if cell % 1024 == 0 && cancelled() {
                return Err(Error::Cancelled);
            }
            let p = coordinate(grid, cell);
            for axis in Axis::ALL {
                let d = axis.index();
                let mut hi = p;
                hi[d] += 1;
                let index = grid.face_unchecked(axis, hi);
                let full = h[(d + 1) % 3] * h[(d + 2) % 3];
                let field = &mut flux[d];
                field[index] = if cut.open_areas(axis)[index] == full {
                    0.
                } else {
                    checked(field[index] + field[grid.face_unchecked(axis, p)])?
                };
            }
        }
        let mut ends = 0.;
        for axis in Axis::ALL {
            let d = axis.index();
            if cut.crossed()[d] == [false; 2] {
                continue;
            }
            for mut p in crate::periodic::lower_plane(grid, d) {
                for n in [0, grid.counts()[d]] {
                    p[d] = n;
                    ends += flux[d][grid.face_unchecked(axis, p)].abs();
                }
            }
        }
        checked(ends)
    }
}

/// Balance the sources of a sealed tank whose solids cross its walls. The
/// rates of the solids at these walls add up to `ends` in size and to zero in
/// sum, up to rounding. Spread that defect over the fluid.
pub(super) fn balance_ends(
    cut: &CutCellGeometry,
    ends: f64,
    dt: f64,
    rhs: &mut [f64],
) -> Result<(), Error> {
    if ends == 0. {
        return Ok(());
    }
    let volumes = cut.fluid_volumes();
    let defect = sum(rhs.iter().copied())?;
    let budget = divide(roundoff(64, ends)?, dt)?;
    if defect == 0. || defect.abs() > budget {
        return Ok(()); // the solver reports a real imbalance
    }
    let share = divide(defect, sum(volumes.iter().copied())?)?;
    for (value, volume) in rhs.iter_mut().zip(volumes) {
        *value = checked(*value - share * volume)?;
    }
    Ok(())
}
