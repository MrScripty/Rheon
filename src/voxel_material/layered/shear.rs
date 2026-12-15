//! Accepted XY stresses and transverse transport on selected interior X faces.
use super::{Error, LayeredSstSimulation, Mesh, Velocity, buffer, check_limit, finite};
use crate::voxel_material::MAX_VOXEL_AXIS_CELLS;

/// One interior XY edge of the last accepted interval. Positive stress
/// exerts a +X force on the lower volume. Positive advective flux
/// transports X momentum from the lower volume toward +Y.
#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub struct XyShear {
    /// Y derivative of the implicitly diffused U, before projection (1/s).
    pub du_dy_s: f64,
    /// X derivative of V at the start of the interval (1/s).
    pub dv_dx_s: f64,
    /// Harmonic edge viscosity after any realizability limit, minus the
    /// molecular viscosity (m²/s). The extra quadratic stress is separate.
    pub nu_t_m2_s: f64,
    /// Molecular part of the applied shear stress (Pa).
    pub molecular_pa: f64,
    /// Modeled turbulent shear stress including any quadratic term (Pa).
    /// Its negative divided by
    /// density estimates the covariance of velocity fluctuations.
    pub modeled_pa: f64,
    /// Actual shear stress used by both staggered momentum equations (Pa).
    pub total_pa: f64,
    /// Convective flux per area from the actual transported state (Pa).
    /// The limited method averages both Euler stages.
    pub advective_pa: f64,
    /// Same volume rate and stages with U linearly interpolated at the
    /// panel (Pa). Subtract advective_pa to measure numerical shear
    /// relative to this choice of reference flux.
    pub centered_pa: f64,
}

pub(super) struct Momentum<'a> {
    pub velocity: &'a mut Velocity,
    pub shear: Option<&'a mut Recorder>,
    pub balance: Option<&'a mut super::balance::Recorder>,
}

#[cfg(test)]
impl<'a> From<&'a mut Velocity> for Momentum<'a> {
    fn from(velocity: &'a mut Velocity) -> Self {
        Self {
            velocity,
            shear: None,
            balance: None,
        }
    }
}

pub(super) struct Recorder {
    // Interior planes are numbered 1..nx, and slot zero means disabled.
    slot: [u8; MAX_VOXEL_AXIS_CELLS],
    current: Vec<XyShear>,
    next: Vec<XyShear>,
}

impl LayeredSstSimulation {
    /// Select distinct interior X-face indices for XY shear diagnostics.
    /// Call before the first advance. Repeating the same selection is
    /// harmless. Both buffers count against the original memory limit.
    pub fn enable_xy_shear(&mut self, planes: &[usize]) -> Result<(), Error> {
        let m = &self.mesh;
        if self.report.is_some() || planes.is_empty() || planes.len() >= m.nx {
            return Err(Error::InvalidSettings);
        }
        let mut slot = [0; MAX_VOXEL_AXIS_CELLS];
        for (n, &i) in planes.iter().enumerate() {
            if i == 0 || i >= m.nx || slot[i] != 0 {
                return Err(Error::InvalidSettings);
            }
            slot[i] = u8::try_from(n + 1).map_err(|_| Error::InvalidSettings)?;
        }
        if let Some(r) = &self.shear {
            return if r.slot == slot {
                Ok(())
            } else {
                Err(Error::InvalidSettings)
            };
        }
        let count = planes.len() * (m.ny - 1) * m.nz;
        let total = |n: usize| {
            let extra = n
                .checked_mul(size_of::<XyShear>())
                .ok_or(Error::CapacityOverflow)?;
            let size = self
                .bytes
                .checked_add(extra)
                .ok_or(Error::CapacityOverflow)?;
            check_limit(size, self.memory_limit)?;
            Ok::<_, Error>(size)
        };
        total(2 * count)?;
        let current = buffer(count)?;
        let next = buffer(count)?;
        self.bytes = total(current.capacity() + next.capacity())?;
        self.shear = Some(Recorder {
            slot,
            current,
            next,
        });
        Ok(())
    }

    /// Sample an edge at (i dx, y[j], (k + ½) dz) in mesh coordinates.
    /// Returns None before acceptance, on an unselected plane, outside
    /// the grid or wherever the four-cell shear row is absent.
    pub fn xy_shear(&self, point: [usize; 3]) -> Option<XyShear> {
        self.report?;
        let r = self.shear.as_ref()?;
        Some(r.current[r.index(&self.mesh, point)?])
    }
}

impl Recorder {
    fn index(&self, m: &Mesh, [i, j, k]: [usize; 3]) -> Option<usize> {
        let plane = usize::from(self.slot.get(i)?.checked_sub(1)?);
        if j <= m.floor(i - 1) || j >= m.ny || k >= m.nz {
            return None;
        }
        Some((plane * m.nz + k) * (m.ny - 1) + (j - 1))
    }

    pub(super) fn begin(&mut self) {
        self.next.fill(XyShear::default());
    }

    pub(super) fn accept(&mut self) {
        std::mem::swap(&mut self.current, &mut self.next);
    }

    // Only the upper face of the lower U volume records each transfer.
    pub(super) fn transport(
        &mut self,
        m: &Mesh,
        p: [usize; 3],
        carried: f64,
        centered: f64,
        weight: f64,
    ) -> Result<(), Error> {
        let Some(index) = self.index(m, p) else {
            return Ok(());
        };
        let q = &mut self.next[index];
        q.advective_pa = finite(q.advective_pa + weight * m.rho * (carried / (m.dx * m.dz)))?;
        q.centered_pa = finite(q.centered_pa + weight * m.rho * (centered / (m.dx * m.dz)))?;
        Ok(())
    }

    pub(super) fn stress(
        &mut self,
        m: &Mesh,
        p: [usize; 3],
        [du, dv]: [f64; 2],
        mu: f64,
        correction: f64,
        stress: f64,
    ) -> Result<(), Error> {
        let Some(index) = self.index(m, p) else {
            return Ok(());
        };
        let q = &mut self.next[index];
        q.du_dy_s = du;
        q.dv_dx_s = dv;
        // A harmonic mean of identical molecular values can round below
        // nu. The inferred eddy contribution cannot be negative.
        q.nu_t_m2_s = (mu - m.nu).max(0.);
        q.molecular_pa = finite(m.rho * (m.nu * (du + dv)))?;
        q.modeled_pa = finite(m.rho * (q.nu_t_m2_s * (du + dv) + correction))?;
        q.total_pa = finite(m.rho * stress)?;
        Ok(())
    }
}
