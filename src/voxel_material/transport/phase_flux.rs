//! Liquid volume and mass carried through every face.
use super::{
    PhaseDonors, TransportWorkspace, VoxelMaterialError as Error, VoxelMaterialState as State,
    checked, donor, multiply, scalar,
};
use crate::Axis;
use crate::voxel_material::ordered::in_rows;
use std::ops::Range;

const LANES: usize = 64;

/// Fluxes through faces that take their fraction from `traces`. Returns
/// false, possibly with wrong fluxes, if a face needs the general way.
fn swept(
    [gas, contrast]: [f64; 2],
    rates: &[f64],
    traces: &[f64],
    phase: &mut [f64],
    mass: &mut [f64],
) -> bool {
    let mut plain = true;
    let inputs = rates.iter().zip(traces);
    for ((&q, &f), (phase, mass)) in inputs.zip(phase.iter_mut().zip(mass)) {
        let carried = q * f;
        let light = gas * q;
        let sum = light + contrast * carried;
        let normal = |x: f64| (x.abs() >= f64::MIN_POSITIVE) & (x.abs() <= f64::MAX);
        let good = normal(light) & normal(sum) & ((sum > 0.) == (q > 0.));
        plain &= (q == 0.) | good;
        *phase = if q == 0. { 0. } else { carried };
        *mass = if q == 0. { 0. } else { sum };
    }
    plain
}

impl TransportWorkspace {
    /// Whether rows away from walls skip the general transport.
    pub(super) fn whole_rows(&self) -> bool {
        #[cfg(test)]
        return !self.general_rows;
        #[cfg(not(test))]
        true
    }

    pub(super) fn build_phase_mass_flux(
        &mut self,
        state: &State,
        donors: PhaseDonors<'_>,
    ) -> Result<(), Error> {
        for axis in Axis::ALL {
            let d = axis.index();
            let mut phase = std::mem::take(&mut self.h[d]);
            let mut mass = std::mem::take(&mut self.j[d]);
            let result = self.phase_mass_flux(state, donors, axis, &mut phase, &mut mass);
            state.periodic.copy_seam(&self.grid, axis, &mut phase);
            state.periodic.copy_seam(&self.grid, axis, &mut mass);
            self.h[d] = phase;
            self.j[d] = mass;
            result?;
        }
        Ok(())
    }

    fn phase_mass_flux(
        &self,
        state: &State,
        donors: PhaseDonors<'_>,
        axis: Axis,
        phase: &mut [f64],
        mass: &mut [f64],
    ) -> Result<(), Error> {
        let d = axis.index();
        let dims = self.grid.face_counts(axis);
        let rho = state.materials.gas().density();
        let contrast = state.materials.liquid().density() - rho;
        let traces = donors
            .traces
            .filter(|_| self.diffusion.is_none() && !state.periodic.0[d] && self.whole_rows());
        in_rows(
            dims,
            phase,
            mass,
            &mut || false,
            || (),
            |(), p, phase, mass| {
                let len = phase.len();
                let general = |range: Range<usize>, phase: &mut [f64], mass: &mut [f64]| {
                    for i in range {
                        let p = [p[0] + i, p[1], p[2]];
                        if let Some(rates) = self.face_flux(state, donors, axis, p)? {
                            (phase[i], mass[i]) = rates;
                        }
                    }
                    Ok::<_, Error>(())
                };
                let traces = traces.filter(|_| d == 0 || (p[d] > 0 && p[d] + 1 < dims[d]));
                let Some(traces) = traces else {
                    return general(0..len, phase, mass);
                };
                // Faces on the ends of the domain can have a reservoir.
                let first = usize::from(d == 0 && p[0] == 0);
                let end = len - usize::from(d == 0 && p[0] + len == dims[0]);
                let end = end.max(first);
                general(0..first, phase, mass)?;
                let row = self.grid.face_unchecked(axis, p);
                for start in (first..end).step_by(LANES) {
                    let part = start..end.min(start + LANES);
                    let faces = row + part.start..row + part.end;
                    let good = swept(
                        [rho, contrast],
                        &self.q[d][faces.clone()],
                        &traces[d][faces],
                        &mut phase[part.clone()],
                        &mut mass[part.clone()],
                    );
                    if !good {
                        general(part, phase, mass)?;
                    }
                }
                general(end..len, phase, mass)
            },
            Ok,
        )
    }

    /// Phase and mass rate of one face. Nothing for the copy on a seam.
    fn face_flux(
        &self,
        state: &State,
        donors: PhaseDonors<'_>,
        axis: Axis,
        p: [usize; 3],
    ) -> Result<Option<(f64, f64)>, Error> {
        let d = axis.index();
        if state.periodic.0[d] && p[d] == self.grid.counts()[d] {
            return Ok(None);
        }
        let q = self.q[d][self.grid.face_unchecked(axis, p)];
        let diffusive = self
            .diffusion
            .map_or(Ok(0.0), |mix| mix.volume_flux(state, axis, p))?;
        if q == 0.0 && diffusive == 0.0 {
            return Ok(Some((0.0, 0.0)));
        }
        let advected = if q == 0.0 {
            0.0
        } else {
            let upstream = donor(state, axis, p, q)?;
            scalar(q * donors.trace(&self.grid, self.phase_scheme, axis, p, q, upstream))?
        };
        let phase = if diffusive == 0.0 {
            advected
        } else {
            checked(advected + diffusive)?
        };
        let materials = state.materials;
        let contrast = materials.liquid().density() - materials.gas().density();
        let gas = multiply(materials.gas().density(), q)?;
        let mass = checked(gas + scalar(contrast * phase)?)?;
        if diffusive == 0.0 && (mass == 0.0 || mass.is_sign_positive() != q.is_sign_positive()) {
            return Err(Error::ArithmeticFailure);
        }
        Ok(Some((phase, mass)))
    }
}
