//! Resolve different phase fractions on the outlets of a common donor.
//! Create the trajectory only if a mixed, subdivided outlet needs it. All
//! traces of a sweep share it and one allowance of visits.
use super::{Error, Face, Graph, geometric::PatchPlane};
use crate::{
    cut_cell::{
        fragments::{ApertureSweep, FragmentGeometry},
        swept::{AperturePlane, BodyMotion, PatchSweep},
    },
    voxel_material::moving::Walls,
};

pub(super) struct Openings<'a> {
    poses: [&'a FragmentGeometry; 2],
    dt: f64,
    path: Path<'a>,
}

enum Path<'a> {
    Rest,
    Mesh(Box<PatchSweep<'a>>),
    Prism(Box<ApertureSweep>),
}

/// Whether the trace on this outlet follows a trajectory of the walls.
pub(super) fn needs_sweep(
    graph: &Graph<'_>,
    face: Face,
    plane: Option<PatchPlane>,
) -> Result<bool, Error> {
    let (Some(id), Some(_)) = (face.patch, plane) else {
        return Ok(false);
    };
    let parts = graph.parts.as_ref().ok_or(Error::GeometryMismatch)?;
    parts
        .old
        .geometry
        .divided_outlet(id, face.high)
        .map_err(Error::MovingGeometry)
}

impl<'a> Openings<'a> {
    pub(super) fn new(
        graph: &Graph<'a>,
        walls: Walls<'a>,
        dt: f64,
        cancel: &mut impl FnMut() -> bool,
    ) -> Result<Self, Error> {
        let parts = graph.parts.as_ref().ok_or(Error::GeometryMismatch)?;
        let poses = [&parts.old.geometry, parts.end];
        let [a, b] = poses.map(|pose| pose.cut());
        let path = if walls.stationary() {
            Path::Rest
        } else if a.is_fragmented() && !a.is_fragmented_shell() {
            let w = BodyMotion::for_walls(walls, dt)?[0];
            let prism = ApertureSweep::new(a, b, w.pivot_m, w.displacement_m, w.rotation_rad[1])
                .map_err(Error::MovingGeometry)?;
            Path::Prism(Box::new(prism))
        } else {
            let motion = BodyMotion::for_walls(walls, dt)?;
            let motion = &motion[..walls.0.len()];
            Path::Mesh(Box::new(PatchSweep::from_bodies(a, b, motion, cancel)?))
        };
        Ok(Self { poses, dt, path })
    }

    /// Visits that all traces may use together.
    pub(super) fn allowance(&self) -> usize {
        match &self.path {
            Path::Mesh(mesh) => mesh.remaining(),
            _ => usize::MAX,
        }
    }

    /// PLIC and solid are clipped at the same time. The pressure solve
    /// determines the total volume flux. This ratio only splits it
    /// between the two phases. Take the visits from `left`.
    pub(super) fn trace(
        &self,
        face: Face,
        plane: Option<PatchPlane>,
        graph: &Graph<'_>,
        left: &mut usize,
    ) -> Result<Option<f64>, Error> {
        if !needs_sweep(graph, face, plane)? {
            return Ok(None);
        }
        let (Some(id), Some(mut plane)) = (face.patch, plane) else {
            return Ok(None);
        };
        let [old, end] = self.poses;
        let d = face.axis.index();
        plane.travel[d] = self.dt * graph.panels[id].speed / old.geometry().spacing()[d];
        let mut front = AperturePlane {
            n: plane.n,
            k: plane.k,
            travel: plane.travel,
            at: f64::from(face.high),
        };
        let [minority, wet] = match &self.path {
            Path::Rest => {
                let area = old.patch_area_m2(id).map_err(Error::MovingGeometry)?;
                let [a, b] = old
                    .aperture_phase_moments_m2(id, face.high, plane.n, plane.k, plane.travel)
                    .map_err(Error::MovingGeometry)?;
                [a + b, area]
            }
            Path::Prism(prism) => prism
                .phase(old, end, id, front)
                .map_err(Error::MovingGeometry)?,
            Path::Mesh(mesh) => {
                let patch = old.fixed_patch(id).map_err(Error::MovingGeometry)?;
                if id >= old.faces().len() {
                    front.at = patch.at;
                }
                mesh.phase_within(patch, front, left, || false)?
            }
        };
        if wet == 0. {
            // The mean opening of a sliver can round to zero.
            return Ok(None);
        }
        if wet <= 0.
            || !wet.is_finite()
            || !minority.is_finite()
            || !(0.0..=wet).contains(&minority)
        {
            return Err(Error::GeometryMismatch);
        }
        let ratio = minority / wet;
        Ok(Some(if plane.gas { 1. - ratio } else { ratio }))
    }
}
