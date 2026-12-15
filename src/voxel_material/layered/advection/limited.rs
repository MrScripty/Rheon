//! Bounded linear reconstruction on the staggered velocity grids.
//! Both Euler stages transport with the same solenoidal volume rates.
use super::{
    AdvectionReport, Axis, Error, InletTangents, Ledger, Mesh, Point, Transport, Velocity, divide,
    finite,
};
use crate::voxel_material::{allocate, capacity, check_limit};

/// Components can advance independently since their volume rates are
/// frozen. Reuse a pair of single-component vectors across X, Y and Z.
pub(in crate::voxel_material::layered) struct Limited {
    stage: Vec<f64>,
    scale: Vec<f64>,
}

#[derive(Clone, Copy)]
pub(super) struct Stage<'a> {
    field: &'a [f64],
    scale: &'a [f64],
}

// Ratio of the donor-to-interface distance to the two-neighbour
// span. Along Y the V samples sit on primal faces. U and W sit at
// layer centres. An upstream or downstream half volume does not move
// the MAC sample itself.
fn reach(m: &Mesh, a: Axis, b: Axis, j: usize, positive: bool) -> f64 {
    if b != Axis::Y {
        return 0.25;
    }
    if a == Axis::Y {
        let h = m.h[if positive { j } else { j - 1 }];
        (0.5 * h) / (m.h[j - 1] + m.h[j])
    } else {
        (0.5 * m.h[j]) / (m.spacing_y(j) + m.spacing_y(j + 1))
    }
}

impl Stage<'_> {
    pub(super) fn speed(self, m: &Mesh, a: Axis, p: Point) -> f64 {
        if m.blocked(a, p) {
            0.
        } else {
            self.field[m.grid.face_unchecked(a, p)]
        }
    }

    // Called on free interior links only. Stencils stop at fixed
    // samples and exterior boundaries, including half-open lip links.
    pub(super) fn reconstruct(
        self,
        t: &Transport<'_>,
        a: Axis,
        b: Axis,
        up: Point,
        down: Point,
        positive: bool,
    ) -> Result<f64, Error> {
        let m = t.mesh;
        let index = m.grid.face_unchecked(a, up);
        let donor = self.field[index];
        let Some(back) = t.neighbor(a, up, b, !positive).filter(|&q| !t.fixed(a, q)) else {
            return Ok(donor);
        };
        let backward = finite(donor - self.speed(m, a, back))?;
        let forward = finite(self.speed(m, a, down) - donor)?;
        if !((forward > 0. && backward > 0.) || (forward < 0. && backward < 0.)) {
            return Ok(donor);
        }
        let ratio = reach(m, a, b, up[1], positive);
        let central = finite(ratio * backward + ratio * forward)?;
        let change = central.abs().min(backward.abs()).min(forward.abs());
        finite(donor + self.scale[index] * change.copysign(forward))
    }
}

impl Transport<'_> {
    // A correction d leaves the donor with a reflected contribution
    // u-d. Both u+d and u-d lie within the three-sample stencil. With
    // total exported fraction C, the residual mass 1-C can supply at
    // most that weight of reflected states. One scale for every outgoing
    // link of this donor enforces C*scale <= 1-C even in multiple axes.
    fn limiter(&self, a: Axis, p: Point) -> Result<f64, Error> {
        let mut outgoing = 0.;
        for b in Axis::ALL {
            if b == Axis::Z && self.mesh.nz == 1 {
                continue;
            }
            for high in [false, true] {
                let rate = self.rate(a, p, b, high, self.neighbor(a, p, b, high));
                outgoing += if high { rate } else { -rate }.max(0.);
            }
        }
        let c = finite(divide(self.dt, self.volume(a, p)?)? * outgoing)?;
        if c > 1. {
            return Err(Error::Courant {
                actual: c,
                limit: 1.,
            });
        }
        Ok(if c <= 0.5 { 1. } else { (1. - c) / c })
    }
}

// The periodic duplicate is only written once all stages are complete.
fn visit(
    mesh: &Mesh,
    a: Axis,
    cancelled: &mut impl FnMut() -> bool,
    mut f: impl FnMut(Point, usize) -> Result<(), Error>,
) -> Result<(), Error> {
    let [nx, ny, _] = mesh.grid.face_counts(a);
    for k in 0..mesh.nz {
        for j in 0..ny {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            let start = mesh.grid.face_unchecked(a, [0, j, k]);
            for i in 0..nx {
                f([i, j, k], start + i)?;
            }
        }
    }
    Ok(())
}

impl Limited {
    pub(in crate::voxel_material::layered) fn new(
        m: &Mesh,
        used: usize,
        limit: usize,
    ) -> Result<(Self, usize), Error> {
        let len = Axis::ALL
            .map(|a| m.grid.face_len(a))
            .into_iter()
            .max()
            .unwrap();
        let total = |extra: usize| {
            let bytes = used.checked_add(extra).ok_or(Error::CapacityOverflow)?;
            check_limit(bytes, limit)?;
            Ok::<_, Error>(bytes)
        };
        total(
            len.checked_mul(2 * size_of::<f64>())
                .ok_or(Error::CapacityOverflow)?,
        )?;
        let stage = allocate(len)?;
        let scale = allocate(len)?;
        let bytes = total(capacity([&stage, &scale].into_iter())?)?;
        Ok((Self { stage, scale }, bytes))
    }

    pub(in crate::voxel_material::layered) fn advect(
        &mut self,
        mesh: &Mesh,
        inlet: InletTangents<'_>,
        old: &Velocity,
        output: super::super::shear::Momentum<'_>,
        dt: f64,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<AdvectionReport, Error> {
        if dt <= 0. || !dt.is_normal() {
            return Err(Error::InvalidTimeStep);
        }
        let t = Transport {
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
            let d = a.index();
            visit(mesh, a, cancelled, |p, index| {
                self.scale[index] = if t.fixed(a, p) { 0. } else { t.limiter(a, p)? };
                Ok(())
            })?;
            let first = Stage {
                field: &old[d],
                scale: &self.scale,
            };
            visit(mesh, a, cancelled, |p, index| {
                self.stage[index] = if t.fixed(a, p) {
                    t.speed(a, p)
                } else {
                    t.update(a, p, Some(first), &mut log)?
                };
                Ok(())
            })?;
            let second = Stage {
                field: &self.stage,
                scale: &self.scale,
            };
            visit(mesh, a, cancelled, |p, index| {
                output[d][index] = if t.fixed(a, p) {
                    t.speed(a, p)
                } else {
                    let end = t.update(a, p, Some(second), &mut log)?;
                    let start = old[d][index];
                    log.mixing
                        .add(t.volume(a, p)? * (end - start) * (end - start));
                    finite(0.5 * start + 0.5 * end)?
                };
                Ok(())
            })?;
        }
        mesh.restore_span(output);
        log.finish(mesh.rho, dt, 0.5)
    }
}

#[cfg(test)]
mod tests;
