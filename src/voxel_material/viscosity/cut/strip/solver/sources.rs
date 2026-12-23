//! Pressure response grouped by the wall that supplied the strain row.
//! The projection observer measures shared velocity changes after assembly.
//! Here retain each contributor's signed impulse before that reduction.
use super::{
    Error, State, WallStrips, advance::transverse_mass, area, buffer, patch_area, viscous_value,
};
use crate::voxel_material::WallSourceResponse;

impl WallStrips {
    pub(in crate::voxel_material::viscosity::cut) fn enable_source_changes(
        &mut self,
        bytes: &mut usize,
        limit: usize,
    ) -> Result<(), Error> {
        let mut changes = buffer(self.columns(), bytes, limit)?;
        changes.resize(self.columns(), ([0.; 4], [0.; 3]));
        self.source_changes = changes;
        Ok(())
    }

    pub(in crate::voxel_material) fn project_sources(
        &self,
        s: &State,
        weights: &[Vec<f64>; 3],
        dt: f64,
        rows: &mut [WallSourceResponse],
    ) -> Result<(), Error> {
        let cut = s.cut_cell_geometry().ok_or(Error::GeometryMismatch)?;
        let profiles = s.strips.as_ref().ok_or(Error::GeometryMismatch)?;
        if cut.walls().len() != rows.len() || self.columns() != self.source_changes.len() {
            return Err(Error::GeometryMismatch);
        }
        for (wall, row) in cut.walls().iter().zip(rows) {
            let patch = patch_area(wall)?;
            for c in profiles.contacts(wall.cell) {
                let line = &self.layout.lines[c.line];
                let (n, t) = (line.n, line.t);
                let (primary, crossing) = self.source_changes[c.line];
                let fraction = 0.5 * patch / area(s.grid.spacing(), n);
                let add = |total: &mut f64, impulse: f64| -> Result<(), Error> {
                    let value = viscous_value(fraction * (impulse / dt))?;
                    *total = viscous_value(*total + value)?;
                    Ok(())
                };
                let dv = -area(s.grid.spacing(), n) * self.impulse[c.line] / line.mass_kg[0];
                add(&mut row.wall_n, weights[t][line.faces[0]] * dv)?;
                for (f, change) in line.faces.into_iter().zip(primary) {
                    add(&mut row.primary_n, weights[t][f] * change)?;
                }
                for ([lo, hi], momentum) in line.normal.into_iter().zip(crossing) {
                    // Equal and opposite impulses need not produce equal
                    // velocity changes on partial dual volumes.
                    let low = s.viscous_ratio(momentum, transverse_mass(s, n, lo)?)?;
                    let high = s.viscous_ratio(-momentum, transverse_mass(s, n, hi)?)?;
                    add(
                        &mut row.transverse_n,
                        weights[n][lo] * low + weights[n][hi] * high,
                    )?;
                }
            }
        }
        Ok(())
    }
}
