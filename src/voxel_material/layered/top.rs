//! Fluxes through the upper opening. Advection uses the accepted
//! incoming field. The pressure diagnostic uses the corrected field.
use super::{Error, Fields, Mesh, SstInflow, finite};
use crate::{Axis, voxel_material::acceleration::Total};

/// Y+ reservoir. The modified pressure at the face is zero.
/// Only entering fluid takes the specified scalar and velocity data.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TopOpening {
    pub backflow: SstInflow,
    /// U and W (m/s) during inflow. None extrapolates each local
    /// tangential speed from inside. Normal speed always evolves.
    pub tangential: Option<[f64; 2]>,
}

/// Upper pressure-face contributions for one accepted interval.
/// Volume and scalar transports are positive magnitudes. These are
/// physical integrals over the top, included in the global budgets.
/// Divide scalar integrals by the duct volume for the mean increments.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TopExchange {
    pub inflow_m3: f64,
    pub outflow_m3: f64,
    /// Incoming volume times [k, ω] (m⁵/s², m³/s).
    pub scalar_in: [f64; 2],
    /// Outgoing volume times [k, ω] (m⁵/s², m³/s).
    pub scalar_out: [f64; 2],
    /// Impulse from the total pressure gradient on the free V half cells.
    /// Uses the adjacent centre pressure minus the zero face pressure.
    pub pressure_impulse_ns: f64,
    /// Gradient impulse contracted with corrected V. This is an internal
    /// pressure work contribution. External gauge pressure work is zero.
    pub pressure_work_j: f64,
}

impl TopOpening {
    pub(super) fn exchange(
        self,
        m: &Mesh,
        old: &Fields,
        next: &Fields,
        dt: f64,
    ) -> Result<TopExchange, Error> {
        let mut incoming = Total::default();
        let mut outgoing = Total::default();
        let mut scalars = [Total::default(); 2];
        let mut impulse = Total::default();
        let mut work = Total::default();
        let weight = dt * m.dx * m.dz;
        for k in 0..m.nz {
            for i in 0..m.nx {
                let f = m.grid.face_unchecked(Axis::Y, [i, m.ny, k]);
                let c = m.grid.cell_unchecked([i, m.ny - 1, k]);
                let volume = finite(weight * old.velocity[1][f])?;
                incoming.add((-volume).max(0.));
                outgoing.add(volume.max(0.));
                for (amount, q) in scalars.iter_mut().zip(&old.q) {
                    amount.add(volume.max(0.) * q[c]);
                }
                let force = weight * next.p[c];
                impulse.add(force);
                work.add(force * next.velocity[1][f]);
            }
        }
        let inflow_m3 = incoming.result()?;
        Ok(TopExchange {
            inflow_m3,
            outflow_m3: outgoing.result()?,
            scalar_in: [
                finite(inflow_m3 * self.backflow.k)?,
                finite(inflow_m3 * self.backflow.omega)?,
            ],
            scalar_out: [scalars[0].result()?, scalars[1].result()?],
            pressure_impulse_ns: impulse.result()?,
            pressure_work_j: work.result()?,
        })
    }
}
