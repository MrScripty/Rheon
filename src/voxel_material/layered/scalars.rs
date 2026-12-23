//! Conservative transport of k and omega with implicit wall-normal diffusion.
//! The common XZ area cancels in every column and in the volume means.
use super::{Cell, Error, Inlet, Mesh, Velocity};
use crate::{
    Axis,
    voxel_material::{
        ChannelSstBalance, ChannelSstReport, MAX_VOXEL_AXIS_CELLS, acceleration::Total, checked,
        divide, finite, multiply, roundoff, sst, sst_column::implicit,
    },
};

mod limited;

/// Transport of k and ω in a graded duct.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScalarTransport {
    /// Upwind values in all directions.
    #[default]
    DonorCell,
    /// Limit streamwise reconstruction on interior X faces. Y and Z
    /// retain donor transport, as do openings and incomplete stencils.
    LimitedX,
}

#[derive(Default)]
struct Ledger {
    before: Total,
    after: Total,
    production: Total,
    destruction: Total,
    cross: Total,
    wall: Total,
    wall_scale: Total,
    inflow: Total,
    outflow: Total,
}

impl Ledger {
    fn wall_flux(&mut self, weight: f64, trace: f64, sample: f64) {
        self.wall.add(weight * (trace - sample));
        self.wall_scale.add(weight * (trace + sample));
    }

    fn finish(self, volume: f64) -> Result<ChannelSstBalance, Error> {
        let mean = |total: Total| divide(total.result()?, volume);
        let before = mean(self.before)?;
        let after = mean(self.after)?;
        let production = mean(self.production)?;
        let destruction = mean(self.destruction)?;
        let cross_diffusion = mean(self.cross)?;
        let wall = mean(self.wall)?;
        let inflow = mean(self.inflow)?;
        let outflow = mean(self.outflow)?;
        let defect = checked(
            (after - before - production + destruction - cross_diffusion - wall - inflow + outflow)
                .abs(),
        )?;
        // In a stiff row the wall trace and implicit sample can almost
        // cancel. Bound the roundoff of the two terms separately.
        let scale = before
            + after
            + production
            + destruction
            + inflow
            + outflow
            + self.cross.absolute / volume
            + mean(self.wall_scale)?;
        let budget = roundoff(256, checked(scale)?)?;
        if defect > budget {
            return Err(Error::Balance {
                stage: "layered SST scalar transport",
                actual: defect,
                budget,
            });
        }
        Ok(ChannelSstBalance {
            before,
            after,
            production,
            destruction,
            cross_diffusion,
            wall,
            inflow,
            outflow,
            defect,
        })
    }
}

pub(super) struct Transport<'a> {
    pub(super) mesh: &'a Mesh,
    pub(super) inlet: &'a Inlet,
    pub(super) velocity: &'a Velocity,
    pub(super) cells: &'a [Cell],
    pub(super) old: &'a [Vec<f64>; 2],
    pub(super) dt: f64,
}

impl Transport<'_> {
    // Outgoing coefficient and incoming scalar value over this interval.
    // All donor states, even across a column boundary, come from old.
    fn explicit(&self, p: [usize; 3], a: usize, log: &mut Ledger) -> Result<(f64, f64), Error> {
        let m = self.mesh;
        let i = m.grid.cell_unchecked(p);
        let q = &self.old[a];
        let h = m.h[p[1]];
        let mut outgoing = 0.;
        let mut incoming = 0.;
        for axis in Axis::ALL {
            if axis == Axis::Z && m.nz == 1 {
                continue;
            }
            let d = axis.index();
            let n = [m.nx, m.ny, m.nz][d];
            let length = [m.dx, h, m.dz][d];
            for side in 0..2 {
                let mut f = p;
                f[d] += side;
                if m.blocked(axis, f) {
                    // The vertical riser is the only solid contact in X.
                    // Its molecular flux uses the old sample, like the
                    // other X diffusion terms. Y walls enter the line solve.
                    if axis == Axis::X {
                        let distance = 0.5 * m.dx;
                        let trace = wall_trace(m.nu, distance)?[a];
                        let weight = divide(multiply(self.dt, divide(m.nu, distance)?)?, m.dx)?;
                        outgoing += weight;
                        incoming += weight * trace;
                        log.wall_flux(h * weight, trace, q[i]);
                    }
                    continue;
                }
                let reservoir = match (axis, f[d]) {
                    (Axis::X, 0) => Some(self.inlet.scalars[p[1] + m.ny * p[2]]),
                    (Axis::X, x) if x == m.nx => Some(self.inlet.backflow),
                    (Axis::Y, 0) => continue,
                    (Axis::Y, y) if y == m.ny => {
                        let Some(top) = m.top else { continue };
                        Some(top.backflow)
                    }
                    _ => None,
                };
                let speed = self.velocity[d][m.grid.face_unchecked(axis, f)];
                let outward = finite(self.dt * if side == 0 { -speed } else { speed } / length)?;
                let export = outward.max(0.);
                let import = (-outward).max(0.);
                if let Some(reservoir) = reservoir {
                    // Openings carry advected scalars only. An inward
                    // pressure-face velocity samples the backflow reservoir.
                    let gain = import * [reservoir.k, reservoir.omega][a];
                    log.inflow.add(h * gain);
                    log.outflow.add(h * export * q[i]);
                    outgoing += export;
                    incoming += gain;
                    continue;
                }
                // The only remaining exterior faces are the periodic Z seam.
                let boundary = f[d] == 0 || f[d] == n;
                let mut peer = p;
                peer[d] = if side == 0 {
                    if boundary { n - 1 } else { p[d] - 1 }
                } else if boundary {
                    0
                } else {
                    p[d] + 1
                };
                let j = m.grid.cell_unchecked(peer);
                let diffusion = if axis == Axis::Y {
                    0.
                } else {
                    let coefficient =
                        0.5 * self.cells[i].diffusion[a] + 0.5 * self.cells[j].diffusion[a];
                    self.dt * coefficient / length / length
                };
                outgoing += export + diffusion;
                incoming += (import + diffusion) * q[j];
            }
        }
        Ok((checked(outgoing)?, finite(incoming)?))
    }
}

#[derive(Clone, Copy)]
struct Wall {
    j: usize,
    conductance: f64,
    trace: [f64; 2],
}

fn wall_trace(nu: f64, distance: f64) -> Result<[f64; 2], Error> {
    let omega = sst::wall_omega(nu, distance).map_err(|_| Error::ArithmeticFailure)?;
    Ok([0., omega])
}

fn wall(m: &Mesh, j: usize) -> Result<Wall, Error> {
    let distance = 0.5 * m.h[j];
    Ok(Wall {
        j,
        conductance: divide(m.nu, distance)?,
        trace: wall_trace(m.nu, distance)?,
    })
}

// Positive cross diffusion enters explicitly. A negative cross term
// contributes a lagged rate to the omega diagonal, separate from destruction.
fn sources(cell: &Cell, a: usize, omega: f64) -> Result<(f64, f64, f64), Error> {
    if a == 0 {
        Ok((multiply(sst::BETA_STAR, omega)?, 0., 0.))
    } else {
        Ok((
            cell.omega_sink,
            cell.cross.max(0.),
            divide((-cell.cross).max(0.), omega)?,
        ))
    }
}

impl Transport<'_> {
    pub(super) fn advance(
        self,
        next: &mut [Vec<f64>; 2],
        method: ScalarTransport,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<ChannelSstReport, Error> {
        let Self {
            mesh,
            cells,
            old,
            dt,
            ..
        } = self;
        let n = mesh.ny;
        if !(1..=MAX_VOXEL_AXIS_CELLS).contains(&n) {
            return Err(Error::UnsupportedCounts);
        }
        if !dt.is_normal() || dt <= 0. {
            return Err(Error::InvalidTimeStep);
        }
        let bottom = wall(mesh, 0)?;
        let ledge = mesh.step.map(|s| wall(mesh, s.height)).transpose()?;
        let lid = if mesh.free_lid {
            None
        } else {
            Some(wall(mesh, n - 1)?)
        };
        let mut ledger = [Ledger::default(), Ledger::default()];
        let mut courant = match method {
            ScalarTransport::DonorCell => 0_f64,
            ScalarTransport::LimitedX => self.limited_x(next, &mut ledger, cancelled)?,
        };
        let mut diagonal = [0.; MAX_VOXEL_AXIS_CELLS];
        let mut interior = [0.; MAX_VOXEL_AXIS_CELLS];
        let mut rhs = [0.; MAX_VOXEL_AXIS_CELLS];
        let mut out = [0.; MAX_VOXEL_AXIS_CELLS];
        let mut scratch = [0.; MAX_VOXEL_AXIS_CELLS];
        for z in 0..mesh.nz {
            for x in 0..mesh.nx {
                if cancelled() {
                    return Err(Error::Cancelled);
                }
                let first = mesh.floor(x);
                let walls = [if first == 0 { Some(bottom) } else { ledge }, lid];
                for j in 0..first {
                    let i = mesh.grid.cell_unchecked([x, j, z]);
                    next[0][i] = 0.;
                    next[1][i] = 0.;
                }
                for (a, log) in ledger.iter_mut().enumerate() {
                    for j in first..n {
                        let p = [x, j, z];
                        let i = mesh.grid.cell_unchecked(p);
                        let transported = match method {
                            ScalarTransport::LimitedX => next[a][i],
                            ScalarTransport::DonorCell => {
                                let (loss, gain) = self.explicit(p, a, log)?;
                                courant = courant.max(loss);
                                // Scan all rows on rejection for the tightest limit.
                                if courant > 1. {
                                    continue;
                                }
                                finite((1. - loss) * old[a][i] + gain)?
                            }
                        };
                        let h = mesh.h[j];
                        let cell = &cells[i];
                        let production = checked(cell.production.rates(cell.strain2)[a])?;
                        let (sink, cross, cross_sink) = sources(cell, a, old[1][i])?;
                        let mass = divide(h, dt)?;
                        diagonal[j] = checked(mass + h * (sink + cross_sink))?;
                        rhs[j] = finite(mass * transported + h * (production + cross))?;
                        if j > first {
                            // Linear interpolation to the shared Y face,
                            // divided by the distance between cell centres.
                            let low = mesh.h[j - 1];
                            let distance = 0.5 * low + 0.5 * h;
                            let d = 0.5 * h / distance * cells[i - mesh.nx].diffusion[a]
                                + 0.5 * low / distance * cell.diffusion[a];
                            interior[j - 1] = divide(d, distance)?;
                        }
                        log.before.add(h * old[a][i]);
                        log.production.add(h * dt * production);
                    }
                    if courant > 1. {
                        continue;
                    }
                    for w in walls.iter().flatten() {
                        diagonal[w.j] += w.conductance;
                        rhs[w.j] += w.conductance * w.trace[a];
                    }
                    implicit::solve(
                        &diagonal[first..n],
                        &interior[first..n - 1],
                        &rhs[first..n],
                        &mut out[first..n],
                        &mut scratch[..n - 1],
                    )?;
                    for w in walls.iter().flatten() {
                        log.wall_flux(dt * w.conductance, w.trace[a], out[w.j]);
                    }
                    for (j, &value) in out[..n].iter().enumerate().skip(first) {
                        if value < 0. || (a == 1 && !value.is_normal()) {
                            return Err(Error::ArithmeticFailure);
                        }
                        let i = mesh.grid.cell_unchecked([x, j, z]);
                        let h = mesh.h[j];
                        let (sink, cross, cross_sink) = sources(&cells[i], a, old[1][i])?;
                        next[a][i] = value;
                        log.after.add(h * value);
                        log.destruction.add(h * dt * sink * value);
                        log.cross.add(h * dt * (cross - cross_sink * value));
                    }
                }
            }
        }
        if courant > 1. {
            return Err(Error::Courant {
                actual: courant,
                limit: 1.,
            });
        }
        let volume = divide(mesh.volume(), multiply(mesh.dx, mesh.dz)?)?;
        let [k, omega] = ledger;
        Ok(ChannelSstReport {
            k: k.finish(volume)?,
            omega: omega.finish(volume)?,
            courant,
            ..ChannelSstReport::default()
        })
    }
}

#[cfg(test)]
mod tests;
