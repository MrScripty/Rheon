//! Conservative momentum transport on staggered control volumes. Each
//! half-cell contributes half its *integrated* primal volume flux. This
//! preserves the discrete continuity equation even across unequal layers.
mod limited;
use super::{Error, InletTangents, Mesh, Velocity};
use crate::{
    Axis,
    voxel_material::{acceleration::Total, checked, divide, finite, multiply},
};
pub(super) use limited::Limited;
use limited::Stage;

/// One explicit advection step over the free staggered masses. Fixed
/// inlet U, wall V and constrained faces on an aligned step participate
/// as boundary states. With limited momentum, impulse and Euler energy
/// terms are averages over the two stages. The energy change equals
/// transport + divergence work − donor dissipation + reconstruction work
/// + explicit increment − RK mixing loss.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AdvectionReport {
    /// Maximum fraction of a dual volume exported during the step.
    pub courant: f64,
    /// Net incoming advective impulse, in N s. Includes transfer to
    /// constrained half cells, distinct from pressure and viscous loads.
    pub impulse: [f64; 3],
    /// Net incoming kinetic energy of donor states.
    pub kinetic_transport_j: f64,
    /// Y+ opening contribution to `impulse`, in N s. Excludes the
    /// prescribed inlet U half-panel. Zero for an impermeable lid.
    pub top_impulse: [f64; 3],
    /// Y+ opening contribution to `kinetic_transport_j`.
    pub top_kinetic_transport_j: f64,
    /// Nonnegative energy lost to upwinding across incoming faces.
    pub donor_dissipation_j: f64,
    /// Kinetic work restored by internal limited fluxes, in joules.
    pub reconstruction_work_j: f64,
    /// Kinetic energy lost when averaging the initial and twice-updated
    /// velocities in SSPRK2. Zero in the donor scheme.
    pub rk_mixing_loss_j: f64,
    /// Nonnegative quadratic term in the forward Euler energy change.
    pub explicit_increment_j: f64,
    /// Signed work from any residual divergence of the old field.
    pub divergence_work_j: f64,
}

#[derive(Default)]
struct Exchange {
    momentum: [Total; 3],
    transport: Total,
}

impl Exchange {
    fn record(&mut self, a: Axis, incoming: f64, donor: f64) {
        self.momentum[a.index()].add(incoming);
        self.transport.add(incoming * donor);
    }

    fn scaled(self, scale: f64) -> Result<([f64; 3], f64), Error> {
        let mut impulse = [0.; 3];
        for (value, sum) in impulse.iter_mut().zip(self.momentum) {
            *value = multiply(scale, sum.result()?)?;
        }
        Ok((impulse, multiply(0.5 * scale, self.transport.result()?)?))
    }
}

#[derive(Default)]
struct Ledger<'a> {
    shear: Option<&'a mut super::shear::Recorder>,
    balance: Option<&'a mut super::balance::Recorder>,
    courant: f64,
    boundary: Exchange,
    top: Exchange,
    dissipation: Total,
    increment: Total,
    divergence: Total,
    reconstruction: Total,
    mixing: Total,
}

impl Ledger<'_> {
    fn finish(self, rho: f64, dt: f64, stage_weight: f64) -> Result<AdvectionReport, Error> {
        if self.courant > 1. {
            return Err(Error::Courant {
                actual: self.courant,
                limit: 1.,
            });
        }
        let weighted = multiply(rho, stage_weight)?;
        let scale = multiply(weighted, dt)?;
        let (impulse, kinetic_transport_j) = self.boundary.scaled(scale)?;
        let (top_impulse, top_kinetic_transport_j) = self.top.scaled(scale)?;
        Ok(AdvectionReport {
            courant: self.courant,
            impulse,
            kinetic_transport_j,
            top_impulse,
            top_kinetic_transport_j,
            donor_dissipation_j: multiply(0.5 * scale, self.dissipation.result()?)?,
            reconstruction_work_j: multiply(scale, self.reconstruction.result()?)?,
            rk_mixing_loss_j: multiply(0.125 * rho, self.mixing.result()?)?,
            explicit_increment_j: multiply(0.5 * weighted, self.increment.result()?)?,
            divergence_work_j: multiply(0.5 * scale, self.divergence.result()?)?,
        })
    }
}

struct Transport<'a> {
    mesh: &'a Mesh,
    inlet: InletTangents<'a>,
    old: &'a Velocity,
    dt: f64,
}

type Point = [usize; 3];

impl Transport<'_> {
    fn fixed(&self, a: Axis, p: Point) -> bool {
        self.mesh.fixed_normal(a, p)
    }

    fn speed(&self, a: Axis, p: Point) -> f64 {
        if self.mesh.blocked(a, p) {
            0.
        } else {
            self.old[a.index()][self.mesh.grid.face_unchecked(a, p)]
        }
    }

    fn discharge(&self, b: Axis, p: Point) -> f64 {
        let m = self.mesh;
        let area = match b {
            Axis::X => m.h[p[1]] * m.dz,
            Axis::Y => m.dx * m.dz,
            Axis::Z => m.dx * m.h[p[1]],
        };
        area * self.speed(b, p)
    }

    fn neighbor(&self, a: Axis, mut p: Point, b: Axis, high: bool) -> Option<Point> {
        let d = b.index();
        if b == Axis::Z {
            let nz = self.mesh.nz;
            p[d] = (p[d] + if high { 1 } else { nz - 1 }) % nz;
        } else if high {
            p[d] += 1;
            if p[d] == self.mesh.grid.face_counts(a)[d] {
                return None;
            }
        } else {
            p[d] = p[d].checked_sub(1)?;
        }
        Some(p)
    }

    // Flux in the positive b direction through the specified side of
    // the a-component's dual volume. Each pressure outlet owns one half
    // cell, closed by the physical outlet face at its full discharge.
    fn rate(&self, a: Axis, p: Point, b: Axis, high: bool, peer: Option<Point>) -> f64 {
        if a == b {
            let here = self.discharge(b, p);
            return match peer {
                Some(q) => 0.5 * here + 0.5 * self.discharge(b, q),
                None => here,
            };
        }
        let mut right = p;
        right[b.index()] += usize::from(high);
        let mut left = right;
        left[a.index()] = if a == Axis::Z && p[2] == 0 {
            self.mesh.nz - 1
        } else {
            p[a.index()] - 1
        };
        // At the lip the neighboring velocity can be constrained while
        // one of these two primal discharges is still wet. Zero only the
        // blocked primal face and book the surviving flux as an exchange.
        let half = 0.5 * self.discharge(b, left);
        if (a == Axis::X && p[0] == self.mesh.nx) || (a == Axis::Y && p[1] == self.mesh.ny) {
            half
        } else {
            half + 0.5 * self.discharge(b, right)
        }
    }

    // Pressure openings retain their actual normal speed. Transverse
    // donors depend on the boundary crossed, including at the corners.
    fn exterior(&self, a: Axis, b: Axis, [i, j, k]: Point, u: f64) -> f64 {
        if b == Axis::Y {
            return match self.mesh.top.and_then(|top| top.tangential) {
                Some([x, z]) => [x, u, z][a.index()],
                None => u,
            };
        }
        match a {
            Axis::X => u,
            Axis::Y if i == 0 => self.inlet.v[j + (self.mesh.ny + 1) * k],
            Axis::Z if i == 0 => self.inlet.w[j + self.mesh.ny * k],
            _ if self.mesh.top.is_some() => u,
            _ => 0.,
        }
    }

    fn volume(&self, a: Axis, p: Point) -> Result<f64, Error> {
        let m = self.mesh;
        let h = if a == Axis::Y {
            m.spacing_y(p[1])
        } else {
            m.h[p[1]]
        };
        let width = if a == Axis::X && p[0] == m.nx {
            0.5 * m.dx
        } else {
            m.dx
        };
        checked(width * m.dz * h)
    }

    fn update(
        &self,
        a: Axis,
        p: Point,
        stage: Option<Stage<'_>>,
        log: &mut Ledger<'_>,
    ) -> Result<f64, Error> {
        let volume = self.volume(a, p)?;
        let speed = |point| match stage {
            None => self.speed(a, point),
            Some(s) => s.speed(self.mesh, a, point),
        };
        let u = speed(p);
        let mut outgoing = 0.;
        let mut net_momentum = 0.;
        let mut net_volume = 0.;
        let mut loss = 0.;
        for b in Axis::ALL {
            // A one-plane periodic flux re-enters its own volume.
            if b == Axis::Z && self.mesh.nz == 1 {
                continue;
            }
            let mut momentum = 0.;
            let mut flux = 0.;
            for high in [false, true] {
                let peer = self.neighbor(a, p, b, high);
                let rate = self.rate(a, p, b, high, peer);
                let outward = if high { rate } else { -rate };
                let donor = if outward < 0. {
                    let incoming = match peer {
                        Some(q) => speed(q),
                        None => self.exterior(a, b, p, u),
                    };
                    loss -= outward * (incoming - u) * (incoming - u);
                    incoming
                } else {
                    outgoing += outward;
                    u
                };
                // A free internal link sees the same donor, direction
                // and limited state from either adjacent volume. Its
                // correction work is counted once on the receiving side.
                let mut state = donor;
                if let (Some(s), Some(q)) = (stage, peer)
                    && outward != 0.
                    && !self.fixed(a, q)
                {
                    let (up, down) = if outward > 0. { (p, q) } else { (q, p) };
                    state = s.reconstruct(self, a, b, up, down, rate > 0.)?;
                    if outward < 0. {
                        log.reconstruction
                            .add(-outward * (state - donor) * (u - donor));
                    }
                }
                let carried = outward * state;
                if a == Axis::X {
                    let weight = if stage.is_some() { 0.5 } else { 1. };
                    if b == Axis::X
                        && let Some(balance) = &mut log.balance
                    {
                        balance.axial(p, weight * if high { carried } else { -carried });
                    }
                    if b == Axis::Y
                        && high
                        && (log.shear.is_some() || log.balance.is_some())
                        && let Some(q) = peer
                    {
                        let h = &self.mesh.h;
                        let t = h[p[1]] / (h[p[1]] + h[q[1]]);
                        let centered = rate * ((1. - t) * u + t * speed(q));
                        if let Some(shear) = &mut log.shear {
                            shear.transport(self.mesh, q, carried, centered, weight)?;
                        }
                        if let Some(balance) = &mut log.balance {
                            balance.transport(
                                q,
                                weight * rate,
                                weight * carried,
                                weight * centered,
                            );
                        }
                    }
                }
                if peer.is_none_or(|q| self.fixed(a, q)) {
                    log.boundary.record(a, -carried, donor);
                    if b == Axis::Y && high && peer.is_none() && self.mesh.top.is_some() {
                        log.top.record(a, -carried, donor);
                    }
                }
                momentum += carried;
                flux += outward;
            }
            net_momentum += momentum;
            net_volume += flux;
        }
        let factor = divide(self.dt, volume)?;
        log.courant = log.courant.max(finite(factor * outgoing)?);
        let du = -factor * net_momentum;
        // On an incoming face, 2 u donor = u² + donor² − (donor−u)².
        // The interior donor² transports cancel in the global sum.
        log.dissipation.add(loss);
        log.increment.add(volume * du * du);
        log.divergence.add(-net_volume * u * u);
        finite(u + du)
    }
}

pub(super) fn advect(
    mesh: &Mesh,
    inlet: InletTangents<'_>,
    old: &Velocity,
    output: super::shear::Momentum<'_>,
    dt: f64,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<AdvectionReport, Error> {
    if !dt.is_normal() || dt <= 0. {
        return Err(Error::InvalidTimeStep);
    }
    let transport = Transport {
        mesh,
        inlet,
        old,
        dt,
    };
    let mut log = Ledger {
        shear: output.shear,
        balance: output.balance,
        ..Ledger::default()
    };
    let output = output.velocity;
    for a in Axis::ALL {
        let [nx, ny, _] = mesh.grid.face_counts(a);
        for k in 0..mesh.nz {
            for j in 0..ny {
                if cancelled() {
                    return Err(Error::Cancelled);
                }
                for i in 0..nx {
                    let p = [i, j, k];
                    let index = mesh.grid.face_unchecked(a, p);
                    output[a.index()][index] = if transport.fixed(a, p) {
                        transport.speed(a, p)
                    } else {
                        transport.update(a, p, None, &mut log)?
                    };
                }
            }
        }
    }
    mesh.restore_span(output);
    log.finish(mesh.rho, dt, 1.)
}

#[cfg(test)]
mod tests;
