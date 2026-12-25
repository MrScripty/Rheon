//! Three-dimensional wall integration on a fixed single-phase cut mesh.
//! Accepted and trial states own independent profiles. Geometry, scratch
//! and the unpublished interval loads belong to the simulation.
pub use super::super::planar::strip::WallStripFootprint;
use super::super::planar::strip::{Layout, Line, buffer, layout};
use super::super::{
    MaterialViscosityWorkspace as Workspace, WallSample, divide, multiply, patch_area, visit_terms,
};
use super::{Axis, Error, Partition, State, Strip, checked, partition};
use crate::voxel_material::viscosity::{Region, viscous_value};
use crate::voxel_material::{ViscosityReport, face_mass, roundoff};

mod advance;
mod grading;
mod sources;
use grading::{Choice, ProfilePlan};

// Each MAC column supplies half a patch to the wall cell on either side.
// Geometry checks guarantee full coplanar footprints on both sides.
#[derive(Clone, Copy)]
struct Contact {
    cell: usize,
    component: usize,
    face: usize,
    line: usize,
    distance: f64,
}

pub(in crate::voxel_material) struct Profiles {
    pub(in crate::voxel_material) split: usize,
    pub(in crate::voxel_material) minimum: usize,
    pub(in crate::voxel_material) tapered: bool,
    pub(in crate::voxel_material) depth_m: Option<f64>,
    first_stride: usize,
    pub(in crate::voxel_material) bytes: usize,
    contacts: Vec<Contact>,
    deviations: Vec<f64>,
}

pub(in crate::voxel_material) struct WallStrips {
    pub(in crate::voxel_material::viscosity::cut) layout: Layout,
    pub(in crate::voxel_material::viscosity::cut) edges: bool,
    pub(in crate::voxel_material) forcing: bool,
    plan: ProfilePlan,
    scratch: Strip<4>,
    phase: f64,
    impulse: Vec<f64>,
    source_changes: Vec<([f64; 4], [f64; 3])>,
    shear: Vec<[f64; 3]>,
    spacing: Vec<f64>,
}

fn area(h: [f64; 3], n: usize) -> f64 {
    h[(n + 1) % 3] * h[(n + 2) % 3]
}

#[derive(Clone, Copy)]
struct Resolution {
    split: usize,
    minimum: usize,
    tapered: bool,
    depth_m: Option<f64>,
}

impl Resolution {
    fn parents(self, line: &Line, h: [f64; 3], rho: f64) -> Result<[Partition; 4], Error> {
        let mut parents = partition(
            line.mass_kg,
            multiply(area(h, line.n), rho)?,
            line.wet,
            self.split,
            self.depth_m,
        )?;
        if self.minimum > 1 && line.wet < 1. - 128. * f64::EPSILON {
            parents[0].ensure_minimum(self.minimum)?;
        }
        if self.tapered {
            super::partition::taper(&mut parents, self.split)?;
        }
        Ok(parents)
    }
}

impl Profiles {
    fn new(
        lines: &[Line],
        h: [f64; 3],
        rho: f64,
        plan: &ProfilePlan,
        used: &mut usize,
        limit: usize,
    ) -> Result<Self, Error> {
        let start = *used;
        let mut deviations = buffer(plan.scalars, used, limit)?;
        deviations.resize(plan.scalars, 0.);
        let mut contacts = buffer(2 * lines.len(), used, limit)?;
        for (line, col) in lines.iter().enumerate() {
            let first = plan.resolution(line).parents(col, h, rho)?[0];
            let distance = 0.5 * first.layer(0).0;
            for cell in col.cells {
                contacts.push(Contact {
                    cell,
                    component: col.t,
                    face: col.faces[0],
                    line,
                    distance,
                });
            }
        }
        contacts.sort_unstable_by_key(|c| (c.cell, c.component, c.face));
        Ok(Self {
            split: plan.requested_split,
            minimum: plan.base.minimum,
            tapered: plan.base.tapered,
            depth_m: plan.base.depth_m,
            first_stride: plan.first_stride(),
            bytes: *used - start,
            contacts,
            deviations,
        })
    }

    fn contacts(&self, cell: usize) -> &[Contact] {
        let start = self.contacts.partition_point(|c| c.cell < cell);
        let rest = &self.contacts[start..];
        &rest[..rest.partition_point(|c| c.cell == cell)]
    }

    pub(in crate::voxel_material) fn fraction(&self, cell: usize) -> [f64; 3] {
        let mut share = [0.; 3];
        for c in self.contacts(cell) {
            share[c.component] += 0.5;
        }
        share
    }

    // Use the coarsest contributing sample for a conservative spacing
    // diagnostic. There are two tangent components per planar patch.
    fn spacing(&self, cell: usize, mut sample: Option<WallSample>) -> Option<WallSample> {
        let entries = self.contacts(cell);
        if let Some(point) = sample.as_mut() {
            let fallback = if entries.len() == 4 {
                0.
            } else {
                point.distance
            };
            point.distance = entries.iter().map(|c| c.distance).fold(fallback, f64::max);
        }
        sample
    }

    pub(in crate::voxel_material::viscosity::cut) fn endpoint(
        &self,
        s: &State,
        cell: usize,
        base: [f64; 3],
        sample: Option<WallSample>,
    ) -> Result<([f64; 3], Option<WallSample>), Error> {
        let fractions = self.fraction(cell);
        let mut shear = std::array::from_fn(|d| base[d] * (1. - fractions[d]));
        let mu = s.materials.viscosity(s.liquid_fraction[cell]);
        for c in self.contacts(cell) {
            let d = c.component;
            let speed =
                viscous_value(s.velocity[d][c.face] + self.deviations[c.line * self.first_stride])?;
            let stress = viscous_value(mu * (speed / c.distance))?;
            shear[d] = viscous_value(shear[d] + 0.5 * stress)?;
        }
        Ok((shear, self.spacing(cell, sample)))
    }
}

impl WallStrips {
    pub(in crate::voxel_material) fn new(
        s: &State,
        edges: bool,
        split: usize,
        limit: usize,
    ) -> Result<(Self, Profiles, Profiles, usize), Error> {
        Self::build(
            s,
            edges,
            Resolution {
                tapered: false,
                split,
                minimum: 1,
                depth_m: None,
            },
            limit,
        )
    }

    pub(in crate::voxel_material) fn to_depth(
        s: &State,
        edges: bool,
        split: usize,
        depth_m: f64,
        limit: usize,
    ) -> Result<(Self, Profiles, Profiles, usize), Error> {
        Self::build(
            s,
            edges,
            Resolution {
                tapered: false,
                split,
                minimum: 1,
                depth_m: Some(depth_m),
            },
            limit,
        )
    }

    pub(in crate::voxel_material) fn tapered_to_depth(
        s: &State,
        split: usize,
        depth_m: f64,
        limit: usize,
    ) -> Result<(Self, Profiles, Profiles, usize), Error> {
        Self::build(
            s,
            true,
            Resolution {
                tapered: true,
                split,
                minimum: 1,
                depth_m: Some(depth_m),
            },
            limit,
        )
    }

    pub(in crate::voxel_material) fn selected_to_depth(
        s: &State,
        split: usize,
        depth_m: f64,
        limit: usize,
        mut retain: impl FnMut(WallStripFootprint) -> bool,
    ) -> Result<(Self, Profiles, Profiles, usize), Error> {
        Self::build_with_selection(
            s,
            true,
            Resolution {
                tapered: false,
                split,
                minimum: 1,
                depth_m: Some(depth_m),
            },
            limit,
            Choice::Selected(&mut retain),
        )
    }

    #[cfg(test)]
    pub(in crate::voxel_material) fn graded_to_depth(
        s: &State,
        split: usize,
        reduced: usize,
        depth_m: f64,
        limit: usize,
        refine: impl FnMut(WallStripFootprint) -> bool,
    ) -> Result<(Self, Profiles, Profiles, usize), Error> {
        Self::graded_to_depth_with_minimum(s, split, reduced, depth_m, 1, limit, refine)
    }

    pub(in crate::voxel_material) fn graded_to_depth_with_minimum(
        s: &State,
        split: usize,
        reduced: usize,
        depth_m: f64,
        minimum: usize,
        limit: usize,
        mut refine: impl FnMut(WallStripFootprint) -> bool,
    ) -> Result<(Self, Profiles, Profiles, usize), Error> {
        Self::build_with_selection(
            s,
            true,
            Resolution {
                tapered: false,
                split,
                minimum,
                depth_m: Some(depth_m),
            },
            limit,
            Choice::Graded {
                reduced,
                refine: &mut refine,
            },
        )
    }

    fn build(
        s: &State,
        edges: bool,
        resolution: Resolution,
        limit: usize,
    ) -> Result<(Self, Profiles, Profiles, usize), Error> {
        Self::build_with_selection(s, edges, resolution, limit, Choice::Uniform)
    }

    fn build_with_selection(
        s: &State,
        edges: bool,
        resolution: Resolution,
        limit: usize,
        choice: Choice<'_>,
    ) -> Result<(Self, Profiles, Profiles, usize), Error> {
        let cut = s.cut_cell_geometry().ok_or(Error::UnsupportedWallStrips)?;
        let phase = s.liquid_fraction[0];
        let rho = s.materials.density(phase);
        let mu = s.materials.viscosity(phase);
        if !(phase == 0. || phase == 1.)
            || mu <= 0.
            || s.open
                .0
                .iter()
                .flatten()
                .flatten()
                .any(|o| o.inflow().liquid_fraction != phase)
            || s.liquid_fraction
                .iter()
                .zip(cut.fluid_volumes())
                .any(|(&f, &v)| v > 0. && f != phase)
        {
            return Err(Error::UnsupportedWallStrips);
        }
        let mut layout = layout(s, edges, limit)?;
        if layout.lines.is_empty() {
            return Err(Error::UnsupportedWallStrips);
        }
        let (plan, mut bytes) = ProfilePlan::new(s, &mut layout, resolution, choice, rho, limit)?;
        let mut profiles = || {
            Profiles::new(
                &layout.lines,
                s.grid.spacing(),
                rho,
                &plan,
                &mut bytes,
                limit,
            )
        };
        let accepted = profiles()?;
        let trial = profiles()?;
        let mut impulse = buffer(layout.lines.len(), &mut bytes, limit)?;
        impulse.resize(layout.lines.len(), 0.);
        let mut shear = buffer(cut.walls().len(), &mut bytes, limit)?;
        shear.resize(cut.walls().len(), [0.; 3]);
        let mut spacing = buffer(cut.walls().len(), &mut bytes, limit)?;
        spacing.resize(cut.walls().len(), 0.);
        let scratch = Strip {
            layers: buffer(plan.longest + 1, &mut bytes, limit)?,
            depth: [0.; 4],
            rho,
            mu,
        };
        Ok((
            Self {
                layout,
                edges,
                plan,
                scratch,
                phase,
                forcing: false,
                impulse,
                source_changes: Vec::new(),
                shear,
                spacing,
            },
            accepted,
            trial,
            bytes,
        ))
    }

    pub(in crate::voxel_material) fn columns(&self) -> usize {
        self.layout.lines.len()
    }
    pub(in crate::voxel_material) fn reduced_columns(&self) -> usize {
        self.plan.reduced
    }
    pub(in crate::voxel_material) fn profile_scalars(&self) -> usize {
        self.plan.scalars
    }
    pub(in crate::voxel_material) fn conflicts(&self) -> usize {
        self.layout.conflicts
    }
    pub(in crate::voxel_material) fn excluded(&self) -> usize {
        self.layout.excluded()
    }
    pub(in crate::voxel_material) fn interval_shear(&self) -> &[[f64; 3]] {
        &self.shear
    }

    // Each wall link places its entire tangential impulse in the
    // first parent. Internal fluxes are counted separately by observing
    // the change of every primary and shared normal velocity.
    pub(in crate::voxel_material) fn traction_response(
        &self,
        s: &State,
        weights: &[Vec<f64>; 3],
        dt: f64,
        mut audit: Option<&mut super::super::WallStripAudit>,
    ) -> Result<[f64; 3], Error> {
        let mut force = [0.; 3];
        for (line, &impulse) in self.layout.lines.iter().zip(&self.impulse) {
            let a = area(s.grid.spacing(), line.n);
            let change = divide(-multiply(a, impulse)?, line.mass_kg[0])?;
            let w = weights[line.t][line.faces[0]];
            let response = divide(multiply(w, change)?, dt)?;
            force[line.n] = checked(force[line.n] + response)?;
            if let Some(audit) = &mut audit {
                audit.refined(
                    line.n,
                    line.t,
                    a,
                    divide(multiply(a, impulse)?, dt)?,
                    response,
                )?;
            }
        }
        Ok(force)
    }

    // Assemble the existing bulk operator on its usual backend, then
    // remove each covered mixed strain once, including its transpose.
    // Its original absolute row bound still bounds the remaining rows.
    fn assemble(
        &mut self,
        s: &State,
        ws: &mut Workspace,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<f64, Error> {
        let cut = s.cut_cell_geometry().ok_or(Error::GeometryMismatch)?;
        let profiles = s.strips.as_ref().ok_or(Error::GeometryMismatch)?;
        ws.reset();
        ws.assemble_bulk(s, Region::Whole, cancelled)?;
        ws.assemble_exterior_shear(s, Region::Whole, None, &mut *cancelled)?;
        let h = s.grid.spacing();
        let full = multiply(self.scratch.mu, s.grid.cell_volume())?;
        for (i, line) in self.layout.lines.iter().enumerate() {
            if i % 256 == 0 && cancelled() {
                return Err(Error::Cancelled);
            }
            let (t, n) = (line.t, line.n);
            let [a, b] = line.cells.map(|cell| cut.fluid_volumes()[cell]);
            let small = a.min(b);
            let fraction = 4. * small / (small / a + small / b + 2. * small / s.grid.cell_volume());
            for (j, &[lo, hi]) in line.normal.iter().enumerate() {
                let [x, y] = [line.faces[j], line.faces[j + 1]];
                let d_n = viscous_value((s.velocity[t][y] - s.velocity[t][x]) / h[n])?;
                let d_t = viscous_value((s.velocity[n][hi] - s.velocity[n][lo]) / h[t])?;
                let strain = viscous_value(line.sign * d_n + d_t)?;
                let weight = if j == 0 {
                    multiply(fraction, self.scratch.mu)?
                } else {
                    full
                };
                let force = viscous_value(weight * strain)?;
                let x_force = line.sign * viscous_value(force / h[n])?;
                let y_force = viscous_value(force / h[t])?;
                ws.ku[t][x] = viscous_value(ws.ku[t][x] + x_force)?;
                ws.ku[t][y] = viscous_value(ws.ku[t][y] - x_force)?;
                ws.ku[n][lo] = viscous_value(ws.ku[n][lo] + y_force)?;
                ws.ku[n][hi] = viscous_value(ws.ku[n][hi] - y_force)?;
                ws.dissipation =
                    checked(ws.dissipation - ws.power_roundoff.product(force, strain)?)?;
            }
        }
        // Tiny cancellation after subtracting the last covered row is
        // checked again by the independent force-work identity below.
        ws.dissipation = ws.dissipation.max(0.);
        for ((wall, shear), distance) in cut
            .walls()
            .iter()
            .zip(&mut self.shear)
            .zip(&mut self.spacing)
        {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            let a = patch_area(wall)?;
            let share = profiles.fraction(wall.cell);
            *shear = [0.; 3];
            let point = visit_terms(s, cut, wall, a, |dofs, k, terms| {
                let rest = super::super::fallback_fraction(share, terms)?;
                ws.solid_strain(s, dofs, multiply(rest, k)?)?;
                for &(axis, value) in terms {
                    let d = axis.index();
                    shear[d] = viscous_value(shear[d] + (rest * value) / a)?;
                }
                Ok(())
            })?;
            // The pure viscous fluid has a sample on every patch. Keep
            // its distance to avoid repeating the visibility search.
            *distance = profiles
                .spacing(wall.cell, point)
                .ok_or(Error::GeometryMismatch)?
                .distance;
        }
        Ok(ws.spectral_bound())
    }
}
