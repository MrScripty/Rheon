//! Resolve different phase fractions on the outlets of a common donor.
//! Create the trajectory on the first mixed, subdivided outlet only.
//! Its stack storage and visit allowance are shared over this sweep.
use super::{Error, Face, Graph, geometric::PatchPlane};
use crate::{
    cut_cell::{
        fragments::{ApertureSweep, FragmentGeometry},
        swept::{AperturePlane, BodyMotion, PatchSweep},
    },
    voxel_material::moving::Walls,
};

pub(super) struct Openings<'a> {
    poses: Option<[&'a FragmentGeometry; 2]>,
    walls: Walls<'a>,
    dt: f64,
    mesh: Option<PatchSweep<'a>>,
    prism: Option<ApertureSweep>,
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
    pub(super) fn new(graph: &'a Graph<'_>, walls: Walls<'a>, dt: f64) -> Self {
        Self {
            poses: graph.parts.as_ref().map(|p| [&p.old.geometry, p.end]),
            walls,
            dt,
            mesh: None,
            prism: None,
        }
    }

    /// PLIC and solid are clipped at the same time. The pressure solve
    /// determines the total volume flux. This ratio only splits it
    /// between the two phases.
    pub(super) fn trace(
        &mut self,
        face: Face,
        plane: Option<PatchPlane>,
        graph: &Graph<'_>,
        cancel: &mut impl FnMut() -> bool,
    ) -> Result<Option<f64>, Error> {
        if !needs_sweep(graph, face, plane)? {
            return Ok(None);
        }
        let (Some(id), Some(mut plane)) = (face.patch, plane) else {
            return Ok(None);
        };
        let [old, end] = self.poses.ok_or(Error::GeometryMismatch)?;
        let d = face.axis.index();
        plane.travel[d] = self.dt * graph.panels[id].speed / old.geometry().spacing()[d];
        let [minority, wet] = if self.walls.stationary() {
            let area = old.patch_area_m2(id).map_err(Error::MovingGeometry)?;
            let [a, b] = old
                .aperture_phase_moments_m2(id, face.high, plane.n, plane.k, plane.travel)
                .map_err(Error::MovingGeometry)?;
            [a + b, area]
        } else {
            let a = old.cut();
            let b = end.cut();
            let mut front = AperturePlane {
                n: plane.n,
                k: plane.k,
                travel: plane.travel,
                at: f64::from(face.high),
            };
            if a.is_fragmented() && !a.is_fragmented_shell() {
                if cancel() {
                    return Err(Error::Cancelled);
                }
                if self.prism.is_none() {
                    let w = BodyMotion::for_walls(self.walls, self.dt)?[0];
                    self.prism = Some(
                        ApertureSweep::new(a, b, w.pivot_m, w.displacement_m, w.rotation_rad[1])
                            .map_err(Error::MovingGeometry)?,
                    );
                }
                self.prism
                    .as_ref()
                    .ok_or(Error::GeometryMismatch)?
                    .phase(old, end, id, front)
                    .map_err(Error::MovingGeometry)?
            } else {
                let patch = old.fixed_patch(id).map_err(Error::MovingGeometry)?;
                if id >= old.faces().len() {
                    front.at = patch.at;
                }
                if self.mesh.is_none() {
                    let motion = BodyMotion::for_walls(self.walls, self.dt)?;
                    self.mesh = Some(PatchSweep::from_bodies(
                        a,
                        b,
                        &motion[..self.walls.0.len()],
                        &mut *cancel,
                    )?);
                }
                self.mesh
                    .as_mut()
                    .ok_or(Error::GeometryMismatch)?
                    .phase(patch, front, cancel)?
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
