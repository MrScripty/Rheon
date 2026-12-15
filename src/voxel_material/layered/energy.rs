//! Kinetic work over the free staggered masses for one completed interval.
//! The stress operator tests each impulse against the velocity at which
//! its strain was formed. The corrections here take it to midpoint work.
#[cfg(test)]
mod tests;

use super::{AdvectionReport, Error, Fields, Mesh, StressReport, Velocity, checked, pressure};
use crate::{Axis, voxel_material::acceleration::Total};

/// Integrated mean kinetic energy on free faces, in joules. Positive work
/// adds energy. Subtract losses, including the signed correction loss.
/// Pressure terms use the previous modified pressure for the predictor and
/// its increment for the projection. The four residuals compare measured
/// energy changes with the corresponding discrete work budgets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KineticBalance {
    pub initial_j: f64,
    pub final_j: f64,
    /// Difference summed face by face to retain small changes.
    pub change_j: f64,
    /// Transport, divergence, dissipation, reconstruction and time terms.
    pub advection_j: f64,
    pub predictor_inlet_j: f64,
    /// Pressure times volume expansion after advection.
    pub predictor_divergence_j: f64,
    /// Half the squared mass norm of the predictor velocity increment.
    pub predictor_increment_j: f64,
    /// Work supplied by the prescribed inlet U to cancel stress reactions.
    pub stress_inlet_j: f64,
    /// Extra signed stress contraction at the split strain velocities.
    /// Add this to the bulk and wall losses in [StressReport].
    pub correction_loss_j: f64,
    /// Signed work from testing explicit stress against the midpoint
    /// velocity of its substep instead of the initial velocity.
    pub stress_explicit_j: f64,
    /// Half the squared mass norm of the implicit stress increment.
    pub stress_implicit_loss_j: f64,
    pub projection_inlet_j: f64,
    /// Pressure increment times residual volume expansion after projection.
    pub projection_divergence_j: f64,
    /// Half the squared mass norm of the projection increment.
    pub projection_loss_j: f64,
    pub advection_residual_j: f64,
    pub predictor_residual_j: f64,
    pub stress_residual_j: f64,
    pub projection_residual_j: f64,
    /// Direct energy change minus predicted work over the whole step.
    pub residual_j: f64,
}

// The scratch velocity follows each free component through advection,
// prediction, explicit stress and implicit stress. There is no second
// authoritative state and no publication until the step is accepted.
pub(super) struct Audit<'a> {
    m: &'a Mesh,
    old: &'a Fields,
    dt: f64,
    scratch: &'a mut Velocity,
    initial: Total,
    advection: Total,
    predictor: Total,
    predictor_work: PressureWork,
    predictor_increment: Total,
    stress: Total,
    explicit: Total,
    implicit: Total,
}

// A free X or Y face belongs to its low-side fluid cell. A Z face belongs
// to its high-side cell, avoiding the duplicate plane. Pressure outlets
// have only the inner half of a dual cell.
fn visit(
    m: &Mesh,
    axes: &[Axis],
    cancelled: &mut impl FnMut() -> bool,
    mut face: impl FnMut(usize, usize, f64),
) -> Result<(), Error> {
    for &a in axes {
        for k in 0..m.nz {
            for j in 0..m.ny {
                if cancelled() {
                    return Err(Error::Cancelled);
                }
                if a == Axis::Y && j + 1 == m.ny && m.top.is_none() {
                    continue;
                }
                let h = if a == Axis::Y {
                    m.spacing_y(j + 1)
                } else {
                    m.h[j]
                };
                let mass = checked(m.rho * m.dx * m.dz * h)?;
                if mass <= 0. {
                    return Err(Error::ArithmeticFailure);
                }
                let start = m.step.filter(|s| j < s.height).map_or(0, |s| s.lip);
                let p = [
                    start + usize::from(a == Axis::X),
                    j + usize::from(a == Axis::Y),
                    k,
                ];
                let first = m.grid.face_unchecked(a, p);
                for i in start..m.nx {
                    let weight = if a == Axis::X && i + 1 == m.nx {
                        0.5
                    } else {
                        1.
                    };
                    face(a.index(), first + (i - start), mass * weight);
                }
            }
        }
    }
    Ok(())
}

#[derive(Default)]
struct PressureWork {
    inlet: Total,
    divergence: Total,
}

// Discrete integration by parts. Both pressure openings have zero trace.
// A prescribed inlet omits the velocity equation on that half-cell, leaving
// a term in the adjacent cell pressure and the prescribed normal velocity.
fn pressure_work(
    m: &Mesh,
    p: &[f64],
    v: &Velocity,
    dt: f64,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<PressureWork, Error> {
    let mut work = PressureWork::default();
    let scale = dt * m.dx * m.dz;
    for k in 0..m.nz {
        for j in 0..m.ny {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            if j >= m.floor(0) {
                let u = v[0][m.grid.face_unchecked(Axis::X, [0, j, k])];
                let pressure = p[m.grid.cell_unchecked([0, j, k])];
                work.inlet.add(dt * m.dz * m.h[j] * u * pressure);
            }
            for i in 0..m.nx {
                let point = [i, j, k];
                if !m.solid(point) {
                    let flux = pressure::imbalance(m, v, point);
                    work.divergence
                        .add(scale * flux * p[m.grid.cell_unchecked(point)]);
                }
            }
        }
    }
    Ok(work)
}

fn change(mass: f64, before: f64, after: f64) -> f64 {
    mass * (after - before) * (0.5 * after + 0.5 * before)
}

impl<'a> Audit<'a> {
    pub(super) fn new(m: &'a Mesh, old: &'a Fields, dt: f64, scratch: &'a mut Velocity) -> Self {
        Self {
            m,
            old,
            dt,
            scratch,
            initial: Total::default(),
            advection: Total::default(),
            predictor: Total::default(),
            predictor_work: PressureWork::default(),
            predictor_increment: Total::default(),
            stress: Total::default(),
            explicit: Total::default(),
            implicit: Total::default(),
        }
    }

    pub(super) fn advected(
        &mut self,
        v: &Velocity,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<(), Error> {
        self.predictor_work = pressure_work(self.m, &self.old.p, v, self.dt, cancelled)?;
        visit(self.m, &Axis::ALL, cancelled, |d, f, m| {
            let u = self.old.velocity[d][f];
            self.initial.add(0.5 * m * u * u);
            self.advection.add(change(m, u, v[d][f]));
            self.scratch[d][f] = v[d][f];
        })
    }

    pub(super) fn predicted(
        &mut self,
        v: &Velocity,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<(), Error> {
        visit(self.m, &Axis::ALL, cancelled, |d, f, m| {
            let u = self.scratch[d][f];
            self.predictor.add(change(m, u, v[d][f]));
            self.predictor_increment
                .add(0.5 * m * (v[d][f] - u).powi(2));
            self.scratch[d][f] = v[d][f];
        })
    }

    fn explicit_stress(
        &mut self,
        v: &Velocity,
        axes: &[Axis],
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<(), Error> {
        visit(self.m, axes, cancelled, |d, f, m| {
            let before = self.scratch[d][f];
            let du = v[d][f] - before;
            // Explicit rows use the old velocities, even after advection
            // and the pressure predictor have changed the trial field.
            let shift = before - self.old.velocity[d][f] + 0.5 * du;
            self.explicit.add(m * du * shift);
            self.stress.add(change(m, before, v[d][f]));
            self.scratch[d][f] = v[d][f];
        })
    }

    pub(super) fn horizontal(
        &mut self,
        v: &Velocity,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<(), Error> {
        self.explicit_stress(v, &[Axis::X, Axis::Z], cancelled)
    }

    // The V impulses from both mixed rows are tested at the old V even
    // though their tangent velocity derivatives use the implicit solution.
    pub(super) fn transverse(
        &mut self,
        v: &Velocity,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<(), Error> {
        self.explicit_stress(v, &[Axis::Y], cancelled)
    }

    pub(super) fn stressed(
        &mut self,
        v: &Velocity,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<(), Error> {
        visit(self.m, &Axis::ALL, cancelled, |d, f, m| {
            let u = self.scratch[d][f];
            self.stress.add(change(m, u, v[d][f]));
            self.implicit.add(0.5 * m * (v[d][f] - u).powi(2));
            self.scratch[d][f] = v[d][f];
        })
    }

    // Supply the projection increment before it is added to the old field.
    pub(super) fn finish(
        self,
        projected: &Fields,
        advection: &AdvectionReport,
        stress: &StressReport,
        stress_inlet_j: f64,
        correction_loss_j: f64,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<KineticBalance, Error> {
        let v = &projected.velocity;
        let work = pressure_work(self.m, &projected.p, v, self.dt, cancelled)?;
        let mut projection = Total::default();
        let mut loss = Total::default();
        let mut final_energy = Total::default();
        let mut difference = Total::default();
        visit(self.m, &Axis::ALL, cancelled, |d, f, m| {
            let u = self.scratch[d][f];
            projection.add(change(m, u, v[d][f]));
            loss.add(0.5 * m * (v[d][f] - u).powi(2));
            final_energy.add(0.5 * m * v[d][f] * v[d][f]);
            difference.add(change(m, self.old.velocity[d][f], v[d][f]));
        })?;
        let change_j = difference.result()?;
        let advection_j = checked(
            advection.kinetic_transport_j + advection.divergence_work_j
                - advection.donor_dissipation_j
                + advection.reconstruction_work_j
                + advection.explicit_increment_j
                - advection.rk_mixing_loss_j,
        )?;
        let predictor_inlet_j = self.predictor_work.inlet.result()?;
        let predictor_divergence_j = self.predictor_work.divergence.result()?;
        let predictor_increment_j = self.predictor_increment.result()?;
        let predictor_j = predictor_inlet_j + predictor_divergence_j + predictor_increment_j;
        let stress_explicit_j = self.explicit.result()?;
        let stress_implicit_loss_j = self.implicit.result()?;
        let stress_j = stress_inlet_j + stress.end_work_j
            - stress.bulk_loss_j
            - stress.wall_loss_j
            - correction_loss_j
            + stress_explicit_j
            - stress_implicit_loss_j;
        let projection_inlet_j = work.inlet.result()?;
        let projection_divergence_j = work.divergence.result()?;
        let projection_loss_j = loss.result()?;
        let projection_j = projection_inlet_j + projection_divergence_j - projection_loss_j;
        Ok(KineticBalance {
            initial_j: self.initial.result()?,
            final_j: final_energy.result()?,
            change_j,
            advection_j,
            predictor_inlet_j,
            predictor_divergence_j,
            predictor_increment_j,
            stress_inlet_j,
            correction_loss_j,
            stress_explicit_j,
            stress_implicit_loss_j,
            projection_inlet_j,
            projection_divergence_j,
            projection_loss_j,
            advection_residual_j: checked(self.advection.result()? - advection_j)?,
            predictor_residual_j: checked(self.predictor.result()? - predictor_j)?,
            stress_residual_j: checked(self.stress.result()? - stress_j)?,
            projection_residual_j: checked(projection.result()? - projection_j)?,
            residual_j: checked(change_j - (advection_j + predictor_j + stress_j + projection_j))?,
        })
    }
}
