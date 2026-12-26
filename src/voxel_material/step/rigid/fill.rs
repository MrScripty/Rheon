use super::{Budget, Error, MovingCutTank, mean_fraction};
use crate::cut_cell::MAX_PARTS;

impl MovingCutTank {
    /// Initialize water in the world-space half-space
    /// `normal · position_m <= offset_m` and gas elsewhere. The normal
    /// need not have unit length. For water up to a height of 0.095 m
    /// along +Y, use `[0., 1., 0.]` and `0.095`.
    ///
    /// Clips the surface against the actual wet volume of each cell and
    /// each divided control. The reported cell fraction is volume-weighted.
    /// Call before enabling a gas tag or taking a step. This changes
    /// neither the solid pose nor the velocity field.
    pub fn initialize_liquid_half_space(
        &mut self,
        normal: [f64; 3],
        offset_m: f64,
    ) -> Result<(), Error> {
        let sim = &mut self.sim;
        if sim.state.generation() != 0
            || sim.transport.gas_tag.is_some()
            || !offset_m.is_finite()
            || normal.iter().any(|v| !v.is_finite())
            || normal == [0.; 3]
        {
            return Err(Error::InvalidSettings);
        }
        let cut = sim
            .state
            .cut_cell_geometry()
            .ok_or(Error::GeometryMismatch)?;
        let mut budget = Budget {
            used: sim.allocated_bytes,
            limit: sim.config.memory_limit,
        };
        let count = self
            .fragments
            .as_ref()
            .map_or(0, |data| data.fraction.len());
        let mut rows = budget.filled(count, [0.; MAX_PARTS])?;
        let trial = &mut sim.candidate.liquid_fraction;
        let parts = self
            .fragments
            .as_ref()
            .map(|data| (&data.geometry, rows.as_mut_slice()));
        let other = |p| {
            let stretch = sim.state.stretch.as_ref()?;
            stretch.plane_in_lattice(cut.geometry(), p, (normal, offset_m))
        };
        cut.half_space_fractions(normal, offset_m, other, trial, parts)
            .map_err(Error::MovingGeometry)?;
        let check = |v: f64, f: f64| {
            let rho = sim.state.materials().density(f);
            if !(0.0..=1.).contains(&f) || !rho.is_normal() || (v > 0. && !(rho * v).is_normal()) {
                return Err(Error::ArithmeticFailure);
            }
            Ok(())
        };
        if let Some(data) = &self.fragments {
            for (c, &row) in data.geometry.cells().iter().zip(&rows) {
                for (v, f) in c.volume_m3.into_iter().zip(row) {
                    check(v, f)?;
                }
                trial[c.cell] = mean_fraction(c, row)?;
            }
        }
        for (&v, &f) in cut.fluid_volumes().iter().zip(trial.iter()) {
            check(v, f)?;
        }
        let reference = super::super::phase_volumes(&sim.state, trial)?;
        sim.reference_volumes = reference;
        sim.state.liquid_fraction.copy_from_slice(trial);
        if let Some(data) = &mut self.fragments {
            data.fraction.copy_from_slice(&rows);
        }
        Ok(())
    }
}
