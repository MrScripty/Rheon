//! Space-time integrals for a single pressure sweep. The temporary
//! surface raster is released before geometric phase transport.
use super::{Axis, CutCellGeometry, Error, RigidWallVelocity, SweptAperture, Walls, multiply};
use crate::CutCellError;
use crate::cut_cell::{
    MAX_CUT_BODIES,
    fragments::ApertureSweep,
    swept::{BodyMotion, MeshSweep},
};

pub(in crate::voxel_material::pressure) enum Openings {
    Prism(ApertureSweep),
    Mesh(MeshSweep),
}

impl BodyMotion {
    pub(in crate::voxel_material) fn for_walls(
        walls: Walls<'_>,
        dt: f64,
    ) -> Result<[Self; MAX_CUT_BODIES], Error> {
        if walls.0.len() > MAX_CUT_BODIES {
            return Err(Error::InvalidSolidMotion);
        }
        let mut motion = [Self::default(); MAX_CUT_BODIES];
        for (part, w) in motion.iter_mut().zip(walls.0) {
            *part = Self::interval(w, dt)?;
        }
        Ok(motion)
    }

    fn interval(w: &RigidWallVelocity, dt: f64) -> Result<Self, Error> {
        let increment = |v: [f64; 3]| -> Result<[f64; 3], Error> {
            let [x, y, z] = v.map(|x| multiply(dt, x));
            Ok([x?, y?, z?])
        };
        Ok(Self {
            pivot_m: w.pivot_m,
            displacement_m: increment(w.translation_m_s)?,
            rotation_rad: increment(w.angular_velocity_rad_s)?,
        })
    }
}

impl Openings {
    pub(in crate::voxel_material::pressure) fn new(
        old: &CutCellGeometry,
        next: &CutCellGeometry,
        walls: Walls<'_>,
        dt: f64,
        scratch_limit: usize,
        partitioned: bool,
        cancel: &mut impl FnMut() -> bool,
    ) -> Result<Option<Self>, Error> {
        if walls.stationary() {
            return Ok(None);
        }
        if walls.0.len() > 1 {
            let motion = BodyMotion::for_walls(walls, dt)?;
            let sweep =
                MeshSweep::from_bodies(old, next, &motion[..walls.0.len()], scratch_limit, cancel)
                    .map_err(motion_error)?;
            return Ok(Some(Self::Mesh(sweep)));
        }
        let wall = walls.single()?;
        let displacement = BodyMotion::interval(&wall, dt)?;
        let omega = wall.angular_velocity_rad_s;
        let translation = wall.translation_m_s;
        if old.is_fragmented() && !old.is_fragmented_shell() {
            if omega[0] != 0. || omega[2] != 0. {
                return Err(Error::InvalidSolidMotion);
            }
            let motion = ApertureSweep::new(
                old,
                next,
                wall.pivot_m,
                displacement.displacement_m,
                displacement.rotation_rad[1],
            )
            .map_err(Error::MovingGeometry)?;
            return Ok(Some(Self::Prism(motion)));
        }
        // The spanning extrusion uses a 2-D clipping convention without
        // end caps. An axial translation admits an exact displacement
        // flux by differencing cumulative column volumes.
        if old.spanning_axis().is_some()
            || (!partitioned
                && !old.is_fragmented_shell()
                && omega == [0.; 3]
                && translation.into_iter().filter(|&v| v != 0.).count() == 1)
        {
            return Ok(None);
        }
        let sweep = MeshSweep::new(
            old,
            next,
            wall.pivot_m,
            displacement.displacement_m,
            displacement.rotation_rad,
            scratch_limit,
            cancel,
        )
        .map_err(motion_error)?;
        Ok(Some(Self::Mesh(sweep)))
    }

    pub(super) fn body(&self, axis: Axis, i: usize) -> Option<usize> {
        match self {
            Self::Prism(_) => Some(0),
            Self::Mesh(m) => m.face_body(axis, i),
        }
    }

    pub(super) fn may_cross(&self, axis: Axis, i: usize, blocked: bool) -> bool {
        match self {
            Self::Prism(p) => p.may_cross(axis, i),
            // Mesh construction rejects transient openings between two
            // blocked poses. Transient blockage is included in the runs.
            Self::Mesh(m) => !blocked && m.has_transient_blocking(),
        }
    }

    /// Whether a partly covered face with equal openings at both poses
    /// belongs to a body at rest.
    pub(super) fn at_rest(&self, axis: Axis, i: usize) -> bool {
        match self {
            Self::Prism(_) => false,
            Self::Mesh(m) => m.untraced(axis, i),
        }
    }

    pub(super) fn face(&self, axis: Axis, i: usize) -> Result<SweptAperture, CutCellError> {
        match self {
            Self::Prism(p) => p.face(axis, i),
            Self::Mesh(m) => m.face(axis, i),
        }
    }
}

fn motion_error(error: Error) -> Error {
    match error {
        Error::MovingGeometry(CutCellError::InvalidShell) => Error::InvalidSolidMotion,
        other => other,
    }
}
