//! Physical section integrals of the prescribed X− traces.
use super::{Error, Inlet, LayeredSstSimulation, divide};
use crate::voxel_material::{acceleration::Total, multiply};

/// Tangential velocities in m/s carried into the duct at the X− inlet.
/// Each trace spans all layers, including any step. Both must be finite.
#[derive(Clone, Copy, Debug)]
pub struct InletTangents<'a> {
    /// V at Y faces, indexed by j + (ny + 1) * k. Zero on the floor,
    /// below it, and at an impermeable upper wall or lid.
    pub v: &'a [f64],
    /// W at Z faces, indexed by j + ny * k. Zero below the floor.
    /// Omit the periodic duplicate at k = nz.
    pub w: &'a [f64],
}

impl InletTangents<'_> {
    pub(super) fn validate(
        self,
        ny: usize,
        nz: usize,
        floor: usize,
        open_top: bool,
    ) -> Result<(), Error> {
        if self.v.len() != (ny + 1) * nz || self.w.len() != ny * nz {
            return Err(Error::LengthMismatch);
        }
        if floor >= ny
            || !self.v.iter().chain(self.w).all(|x| x.is_finite())
            || self
                .v
                .chunks_exact(ny + 1)
                .any(|r| r[..=floor].iter().any(|&x| x != 0.) || (!open_top && r[ny] != 0.))
            || self
                .w
                .chunks_exact(ny)
                .any(|r| r[..floor].iter().any(|&x| x != 0.))
        {
            return Err(Error::InvalidSettings);
        }
        Ok(())
    }
}

impl Inlet {
    pub(super) fn tangents(&self) -> InletTangents<'_> {
        InletTangents {
            v: &self.v,
            w: &self.w,
        }
    }
}

/// Integrals over all wet inlet panels, including the full periodic span.
/// These use face-mean speeds as piecewise constant values. They exclude
/// pressure forces and any return flow through the pressure openings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InletFlux {
    /// Open area in m².
    pub area_m2: f64,
    /// Incoming volume per second in m³/s.
    pub volume_m3_s: f64,
    /// Incoming mass per second in kg/s.
    pub mass_kg_s: f64,
    /// Incoming axial momentum per second, ∫ρ U² dA, in N.
    pub momentum_x_n: f64,
    /// Transport of modeled turbulent kinetic energy, ∫ρ U k dA, in W.
    pub turbulent_energy_w: f64,
    /// Volume flux weighted by specific dissipation rate, ∫U ω dA, in m³/s².
    pub omega_m3_s2: f64,
    /// Span mean of ∫(1 − U/Uref) dy over the wet height, in m.
    pub displacement_m: f64,
    /// Span mean of ∫(U/Uref)(1 − U/Uref) dy, in m.
    pub momentum_thickness_m: f64,
}

impl LayeredSstSimulation {
    /// Integrate the prescribed inlet using the actual layer widths.
    /// Provide a positive normal reference speed in m/s. Both thicknesses
    /// include the whole section, with negative contributions where U
    /// exceeds the reference. No boundary-layer edge is inferred.
    pub fn inlet_flux(&self, reference_speed_m_s: f64) -> Result<InletFlux, Error> {
        if !(reference_speed_m_s.is_normal() && reference_speed_m_s > 0.) {
            return Err(Error::InvalidSettings);
        }
        let m = &self.mesh;
        let mut area = Total::default();
        let mut volume = Total::default();
        let mut momentum = Total::default();
        let mut energy = Total::default();
        let mut omega = Total::default();
        let mut displacement = Total::default();
        let mut thickness = Total::default();
        for k in 0..m.nz {
            for j in m.floor(0)..m.ny {
                let p = j + m.ny * k;
                let u = self.current.velocity[0][p * (m.nx + 1)];
                let s = self.inlet.scalars[p];
                let panel = multiply(m.h[j], m.dz)?;
                let rate = multiply(u, panel)?;
                area.add(panel);
                volume.add(rate);
                momentum.add(multiply(rate, u)?);
                energy.add(multiply(rate, s.k)?);
                omega.add(multiply(rate, s.omega)?);

                // Accumulate signed deficits directly to retain small
                // differences when the profile is close to uniform.
                let deficit = multiply(
                    m.h[j],
                    divide(reference_speed_m_s - u, reference_speed_m_s)?,
                )?;
                displacement.add(deficit);
                thickness.add(multiply(deficit, divide(u, reference_speed_m_s)?)?);
            }
        }
        let volume_m3_s = volume.result()?;
        Ok(InletFlux {
            area_m2: area.result()?,
            volume_m3_s,
            mass_kg_s: multiply(m.rho, volume_m3_s)?,
            momentum_x_n: multiply(m.rho, momentum.result()?)?,
            turbulent_energy_w: multiply(m.rho, energy.result()?)?,
            omega_m3_s2: omega.result()?,
            displacement_m: divide(displacement.result()?, m.nz as f64)?,
            momentum_thickness_m: divide(thickness.result()?, m.nz as f64)?,
        })
    }
}
