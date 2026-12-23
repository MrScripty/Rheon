//! Viscous work on a prescribed rigid body in a stationary grid.
use super::super::Region;
use super::{
    Axis, CutCellGeometry, Dof, MaterialViscosityWorkspace as Workspace,
    VoxelMaterialError as Error, VoxelMaterialState as State, checked, multiply, patch_area,
};
use crate::CutCellWall;
use crate::voxel_material::{
    RigidWallVelocity, ViscosityReport, coordinate, divide, finite, finite_product,
    moving::{Walls, fragments::Fragments},
    ordered::in_order_by,
};

mod oblique;
mod patches;
mod slot;
#[cfg(test)]
mod tests;

// A long narrow slot can have no full-cell velocity samples at all.
// Accept a half-strip sample only when a single plane cuts the cell,
// both tangential face pairs span the strip and the outlet is open.
fn strip_sample(cut: &CutCellGeometry, patch: &CutCellWall) -> Option<super::Sample> {
    let grid = cut.geometry();
    let p = coordinate(grid, patch.cell);
    let h = grid.spacing();
    let lo: [f64; 3] = std::array::from_fn(|j| grid.origin()[j] + h[j] * p[j] as f64);
    let hi = std::array::from_fn(|j| lo[j] + h[j]);
    let a = patch.area_vector_m2;
    let d = a.iter().position(|v| *v != 0.)?;
    let side = usize::from(a[d] > 0.);
    let plane = patch.centroid_m[d];
    let w = ([lo[d], hi[d]][side] - plane).abs();
    let tol = 128. * f64::EPSILON * (lo[d].abs() + hi[d].abs() + h[d]);
    if (0..3).any(|j| j != d && a[j] != 0.)
        || !w.is_normal()
        || w <= tol
        || w >= h[d]
        || tol > h[d] * 1e-7
    {
        return None;
    }
    let width = w / h[d];
    let eps = tol / h[d] + 4096. * f64::EPSILON;
    if (cut.fluid_volumes()[patch.cell] / grid.cell_volume() - width).abs() > eps {
        return None;
    }
    for (j, axis) in Axis::ALL.into_iter().enumerate() {
        for k in [0, 1] {
            let mut q = p;
            q[j] += k;
            let open = cut.open_areas(axis)[grid.face_index(axis, q)?];
            let expected = if j == d { f64::from(k == side) } else { width };
            if (open * h[j] / grid.cell_volume() - expected).abs() > eps {
                return None;
            }
        }
    }
    // Reject a second facet inside the strip even if volume and face
    // areas alone happen to match. Broad-phase false positives are safe.
    let mut plane_only = true;
    cut.source_mesh().visit_box(lo, hi, |tri| {
        if !(0..3).any(|j| tri.iter().all(|v| v[j] <= lo[j]) || tri.iter().all(|v| v[j] >= hi[j]))
            && tri.iter().any(|v| (v[d] - plane).abs() > tol)
        {
            plane_only = false;
        }
    });
    plane_only.then_some((p, 0.5 * w))
}

/// One of the moving bodies and its velocity.
#[derive(Clone, Copy)]
struct Mover {
    id: usize,
    wall: RigidWallVelocity,
}

impl Mover {
    fn of(walls: Walls<'_>, id: Option<usize>) -> Result<Self, Error> {
        Ok(Self {
            wall: walls.get(id)?,
            id: id.ok_or(Error::InvalidSolidMotion)?,
        })
    }

    /// The only body in a test.
    #[cfg(test)]
    fn only(wall: RigidWallVelocity) -> Self {
        Self { id: 0, wall }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Row {
    Normal,
    Tangential,
}

impl Workspace {
    /// Advance the viscous stage on the disposable candidate at its new
    /// pose. The pivot in `wall` is the pivot at this pose. The reaction is
    /// work-conjugate to the rigid velocity at the participating MAC
    /// locations. With no exterior work, prescribed power equals minus
    /// force dotted with centroid speed minus torque dotted with spin.
    /// At a narrow slot end the shear includes only tangents with visible
    /// wet support. A narrow bore can instead use visible staggered
    /// samples with their own normal offsets. An unresolved patch rejects
    /// the step.
    pub(in crate::voxel_material) fn apply_rigid_wall(
        &mut self,
        state: &mut State,
        wall: Walls<'_>,
        fragments: Option<&Fragments>,
        dt: f64,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<ViscosityReport, Error> {
        if !dt.is_normal() || dt <= 0. {
            return Err(Error::InvalidTimeStep);
        }
        let cut = wall.validate(state)?;
        if state.geometry() != &self.grid {
            return Err(Error::GeometryMismatch);
        }
        if self.eddy.is_some()
            || self.sst.is_some()
            || self.quadratic_outer
            || state.uses_wall_strips()
            || state.developed_axis.is_some()
        {
            return Err(Error::InvalidSettings);
        }
        #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
        if self.gpu.is_some() {
            return Err(Error::InvalidSettings);
        }
        self.reset();
        self.assemble_bulk_with_wall(state, Region::Whole, Some(wall), &mut cancelled)?;
        // Searching the samples needs lines of sight through the mesh. Find
        // them on every thread, then add the rows in patch order.
        let walls = patches::WetWalls::new(state, cut, fragments)?;
        in_order_by(
            16,
            self,
            walls.len(),
            &mut cancelled,
            |_, i| {
                let Some(wet) = walls.get(i)? else {
                    return Ok(None);
                };
                let area = patch_area(&wet.patch)?;
                let mu = state.materials.viscosity(wet.fraction);
                let normal = wet.patch.area_vector_m2.map(|a| a / area);
                let samples = (mu != 0.).then(|| super::anchors(cut, &wet.patch, normal));
                Ok(Some((wet, area, mu, samples)))
            },
            |this, _, found| {
                let Some((wet, area, mu, samples)) = found else {
                    return Ok(());
                };
                let wall = Mover::of(wall, wet.body)?;
                this.add_patch(state, cut, wall, &wet, (area, mu), samples)
            },
        )?;
        self.assemble_exterior_shear(state, Region::Whole, &mut cancelled)?;
        self.advance_viscosity(state, dt, self.spectral_bound(), Region::Whole, cancelled)
            .map(|(report, _, _)| report)
    }

    /// Friction rows of one patch. `samples` is None for an inviscid fluid.
    fn add_patch(
        &mut self,
        state: &State,
        cut: &CutCellGeometry,
        wall: Mover,
        wet: &patches::WetWall,
        (area, mu): (f64, f64),
        samples: Option<Result<super::Anchors, Error>>,
    ) -> Result<(), Error> {
        let patch = &wet.patch;
        let mut force = [0.; 3];
        let distance = if let Some((shear, distance)) =
            self.cap_gap(state, cut, wall, patch, area, mu)?
        {
            force = shear;
            Some(distance)
        } else {
            let mut visit = |dofs: &[Dof; 4], weight, _: &[(Axis, f64)]| {
                let reaction = self.rigid_row(state, cut, wall, dofs, weight, Row::Tangential)?;
                for (sum, value) in force.iter_mut().zip(reaction) {
                    *sum = checked(*sum + value)?;
                }
                Ok(())
            };
            match samples {
                None => None,
                Some(Ok(samples)) => Some(
                    super::visit_anchored(state, cut, patch, (area, mu), &samples, visit)?.distance,
                ),
                Some(Err(Error::UnresolvedWallSample { .. })) => {
                    if let Some(sample) = strip_sample(cut, patch) {
                        let normal = patch.area_vector_m2.map(|a| a / area);
                        let weight = multiply(mu, area)?;
                        super::full_cell_terms(state, sample, normal, weight, None, &mut visit)?;
                        Some(sample.1)
                    } else {
                        let (shear, distance) =
                            match self.slot_shear(state, cut, wall, patch, area, mu) {
                                Err(Error::UnresolvedWallSample { .. }) => {
                                    self.oblique_shear(state, cut, wall, patch, area, mu)?
                                }
                                result => result?,
                            };
                        force = shear;
                        Some(distance)
                    }
                }
                Some(Err(e)) => return Err(e),
            }
        };
        self.cut_shear_totals
            .add(state, patch, wet.fraction, area, force, distance);
        Ok(())
    }

    /// Viscous load on each body in the last [Self::apply_rigid_wall], with
    /// moments about the common solid centroid at the same pose.
    pub(in crate::voxel_material) fn body_reactions(
        &self,
    ) -> &[crate::voxel_material::ForceTorque] {
        &self.body_reactions
    }

    // A cap inside the outermost layer has no full wet cell on its fluid
    // side. The upright prism certifies an open band from the cap to the
    // domain plane on both tangential faces. Approximate its velocity by
    // the MAC mean, at a normal distance of half the actual gap. Each face
    // receives half the panel area. These two factors of two cancel.
    fn cap_gap(
        &mut self,
        state: &State,
        cut: &CutCellGeometry,
        wall: Mover,
        patch: &CutCellWall,
        area: f64,
        mu: f64,
    ) -> Result<Option<([f64; 3], f64)>, Error> {
        let [x, y, z] = patch.area_vector_m2;
        if !cut.is_fragmented() || cut.is_fragmented_shell() || x != 0. || z != 0. || y == 0. {
            return Ok(None);
        }
        let side = usize::from(y > 0.);
        let p = coordinate(&self.grid, patch.cell);
        if p[1] != side * (self.grid.counts()[1] - 1) {
            return Ok(None);
        }
        let (lo, hi) = cut.source_mesh().bounds();
        let cap = [lo[1], hi[1]][side];
        let end = [self.grid.origin()[1], self.grid.upper()[1]][side];
        let gap = (cap - end).abs();
        let h = self.grid.spacing();
        if gap >= h[1] {
            return Ok(None);
        }
        if mu == 0. {
            return Ok(None);
        }
        let unresolved = Error::UnresolvedWallSample { cell: patch.cell };
        if gap <= 16. * f64::EPSILON * (cap.abs() + end.abs() + h[1]) || !gap.is_normal() {
            return Err(unresolved);
        }
        let weight = divide(multiply(mu, area)?, gap)?;
        let mut shear = [0.; 3];
        for d in [0, 2] {
            for side_face in [0, 1] {
                let mut face = p;
                face[d] += side_face;
                let dof = Dof::sample(state, d, face, 1.)?;
                let aperture = cut.open_areas(Axis::ALL[d])[dof.index];
                let width = h[2 - d];
                if dof.mass == 0. || aperture + 4096. * f64::EPSILON * h[1] * width < gap * width {
                    return Err(unresolved);
                }
                let force = self.rigid_row(state, cut, wall, &[dof], weight, Row::Tangential)?;
                shear[d] = checked(shear[d] + force[d])?;
                if state.no_slip_walls.0[1][side] {
                    // Exterior assembly already includes mu*A/h for each
                    // tangent. Add only the missing resistance on the
                    // footprint facing this cap to recover plane Couette flow.
                    let extra = multiply(weight, divide(h[1] - gap, h[1])?)?;
                    self.strain(state, &[dof], extra)?;
                    let total = &mut self.domain_wall_force_n[1][side][d];
                    *total = checked(*total + multiply(extra, state.velocity[d][dof.index])?)?;
                }
            }
        }
        Ok(Some((shear, 0.5 * gap)))
    }

    pub(in crate::voxel_material::viscosity) fn rigid_normal(
        &mut self,
        state: &State,
        walls: Walls<'_>,
        dofs: &[Dof; 2],
        weight: f64,
    ) -> Result<(), Error> {
        let cut = state.cut_cell_geometry().ok_or(Error::GeometryMismatch)?;
        // The other sample may be a prescribed domain velocity. Only
        // the blocked internal face is tied to a moving body.
        let Some(blocked) = dofs
            .iter()
            .find(|d| cut.open_areas(Axis::ALL[d.axis])[d.index] == 0.)
        else {
            return self.strain(state, dofs, weight);
        };
        let wall = Mover::of(walls, cut.face_body(Axis::ALL[blocked.axis], blocked.index))?;
        self.rigid_row(state, cut, wall, dofs, weight, Row::Normal)
            .map(|_| ())
    }

    fn rigid_row(
        &mut self,
        state: &State,
        cut: &CutCellGeometry,
        wall: Mover,
        dofs: &[Dof],
        weight: f64,
        row: Row,
    ) -> Result<[f64; 3], Error> {
        let mut offsets = [0.; 4];
        let mut arms = [None; 4];
        for (i, dof) in dofs.iter().enumerate() {
            let d = dof.axis;
            let axis = Axis::ALL[d];
            let blocked = cut.open_areas(axis)[dof.index] == 0.;
            // Bulk normal derivatives use physical wall speeds instead
            // of the stored zeros. For shear the speed is relative to the
            // rigid field, so the wall's own blocked samples contribute
            // neither a relative velocity nor a net reaction.
            if blocked != (row == Row::Normal) {
                continue;
            }
            let [nx, ny, _] = self.grid.face_counts(axis);
            let k = dof.index;
            let point = self
                .grid
                .face_position(axis, [k % nx, k / nx % ny, k / (nx * ny)])
                .ok_or(Error::GeometryMismatch)?;
            let speed = wall.wall.speed(d, point)?;
            offsets[i] = if blocked { speed } else { -speed };
            arms[i] = Some(std::array::from_fn(|j| {
                point[j] - cut.solid_centroid_m()[j]
            }));
        }
        let strain = self.strain_row::<false>(state, dofs, weight, 0., Some(&offsets))?;
        let mut shear = [0.; 3];
        for (i, dof) in dofs.iter().enumerate() {
            let d = dof.axis;
            let value = state.strain_product(multiply(weight, dof.coefficient)?, strain)?;
            if row == Row::Tangential {
                shear[d] = checked(shear[d] + value)?;
            }
            if let Some(arm) = arms[i] {
                let force = if row == Row::Normal { -value } else { value };
                // A normal force at a short lever arm can produce a
                // subnormal torque. Retain that linear contribution.
                for load in [&mut self.wall_reaction, &mut self.body_reactions[wall.id]] {
                    load.apply_with(Axis::ALL[d], force, arm, finite, finite_product)?;
                }
                self.prescribed_power = checked(
                    self.prescribed_power + self.power_roundoff.product(offsets[i], value)?,
                )?;
                if row == Row::Tangential && dof.mass == 0. {
                    let total = &mut self.constrained_solid_shear_n[d];
                    *total = checked(*total + force)?;
                }
            }
        }
        Ok(shear)
    }
}
