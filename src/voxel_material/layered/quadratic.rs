//! Frozen-field force and work diagnostic. Scatter the cell stress correction
//! with the negative transpose of the exact gradient in closure::Stencil.
use super::{Error, LayeredSstSimulation, Mesh, Velocity, checked, closure::Stencil, sst};
use crate::{Axis, voxel_material::acceleration::Total};
use sst::{ReynoldsLaw, reynolds_stress};

/// Discrete work of replacing raw linear turbulent stress by realizability-
/// limited QCR2000 on the same cell gradient. All forces are on velocity
/// degrees of freedom, including reactions. These are diagnostic quantities,
/// not tractions for estimating physical wall loads.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QuadraticBalance {
    /// Sum over unconstrained MAC faces, including the pressure outlet.
    pub free_force_n: [f64; 3],
    /// Reaction on fixed normal velocities, including the inlet.
    pub fixed_force_n: [f64; 3],
    /// Reaction on zero tangential wall traces in the gradient stencil.
    pub wall_force_n: [f64; 3],
    /// Force dotted with velocity on the free faces.
    pub free_work_w: f64,
    /// Work rate at fixed faces. Stationary walls do no work.
    pub fixed_work_w: f64,
    /// Reduction in pointwise turbulent production due to limiting.
    /// Equal to free plus fixed work up to arithmetic error.
    pub relief_w: f64,
    /// Sum of absolute assembled force components and wall contributions.
    pub force_l1_n: f64,
    /// Sum of absolute face work rates.
    pub power_l1_w: f64,
    /// Lowest QCR realizability factor on any wet cell.
    pub min_scale: f64,
    /// Number of wet cells.
    pub cells: usize,
    /// Wet cells with a QCR realizability factor below one.
    pub limited_cells: usize,
}

struct Scatter<'a> {
    m: &'a Mesh,
    forces: &'a mut Velocity,
    wall: [Total; 3],
}

impl Scatter<'_> {
    fn face(&mut self, a: Axis, mut p: [usize; 3], value: f64) {
        p[2] %= self.m.nz;
        self.forces[a.index()][self.m.grid.face_unchecked(a, p)] += value;
    }

    // Each cell-centred transverse speed is the average of its two faces.
    fn centre(&mut self, a: Axis, mut p: [usize; 3], value: f64) {
        self.face(a, p, 0.5 * value);
        p[a.index()] += 1;
        self.face(a, p, 0.5 * value);
    }

    fn row(&mut self, a: Axis, p: [usize; 3], stress: [f64; 3]) {
        let m = self.m;
        let [i, j, k] = p;
        let d = a.index();
        let mut high = p;
        high[d] += 1;
        let force = stress[d] / [m.dx, m.h[j], m.dz][d];
        self.face(a, p, force);
        self.face(a, high, -force);
        if d != 0 {
            let f = 0.5 * stress[0] / m.dx;
            if i > 0 && m.solid([i - 1, j, k]) {
                // Half slope to the riser at half a cell, half to the right.
                self.wall[d].add(2. * f);
                self.centre(a, p, -f);
            } else {
                self.centre(a, [i.saturating_sub(1), j, k], f);
            }
            self.centre(a, [(i + 1).min(m.nx - 1), j, k], -f);
        }
        if d != 1 {
            if j == m.floor(i) {
                let f = stress[1] / m.h[j];
                self.wall[d].add(f);
                self.centre(a, p, -f);
            } else {
                let f = 0.5 * stress[1] / m.spacing_y(j);
                self.centre(a, [i, j - 1, k], f);
                self.centre(a, p, -f);
            }
            if j + 1 < m.ny {
                let f = 0.5 * stress[1] / m.spacing_y(j + 1);
                self.centre(a, p, f);
                self.centre(a, [i, j + 1, k], -f);
            } else if !m.free_lid {
                let f = stress[1] / m.h[j];
                self.centre(a, p, f);
                self.wall[d].add(-f);
            }
        }
        if d != 2 && m.nz > 1 {
            let f = 0.5 * stress[2] / m.dz;
            self.centre(a, [i, j, (k + m.nz - 1) % m.nz], f);
            self.centre(a, [i, j, (k + 1) % m.nz], -f);
        }
    }

    fn total(
        &self,
        velocity: &Velocity,
        report: &mut QuadraticBalance,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<(), Error> {
        let m = self.m;
        let mut power = [Total::default(); 2];
        for a in Axis::ALL {
            let d = a.index();
            let [nx, ny, _] = m.grid.face_counts(a);
            let mut force = [Total::default(); 2];
            for k in 0..m.nz {
                for j in 0..ny {
                    if cancelled() {
                        return Err(Error::Cancelled);
                    }
                    for i in 0..nx {
                        let p = [i, j, k];
                        let index = m.grid.face_unchecked(a, p);
                        let f = self.forces[d][index];
                        let fixed = m.fixed_normal(a, p);
                        force[usize::from(fixed)].add(f);
                        power[usize::from(fixed)].add(velocity[d][index] * f);
                    }
                }
            }
            report.free_force_n[d] = force[0].result()?;
            report.fixed_force_n[d] = force[1].result()?;
            report.wall_force_n[d] = self.wall[d].result()?;
            report.force_l1_n = checked(
                report.force_l1_n + force[0].absolute + force[1].absolute + self.wall[d].absolute,
            )?;
        }
        report.free_work_w = power[0].result()?;
        report.fixed_work_w = power[1].result()?;
        report.power_l1_w = checked(power[0].absolute + power[1].absolute)?;
        Ok(())
    }
}

impl LayeredSstSimulation {
    /// Assemble the nonlinear correction on the current accepted field
    /// without advancing it. Reuses unpublished trial velocity storage.
    /// An error or cancellation preserves the accepted solution and report.
    /// This is a spatial work check, independent of the split time integrator.
    pub fn quadratic_balance(
        &mut self,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<QuadraticBalance, Error> {
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let m = &self.mesh;
        let stencil = Stencil::new(m, &self.current)?;
        let mut report = QuadraticBalance {
            free_force_n: [0.; 3],
            fixed_force_n: [0.; 3],
            wall_force_n: [0.; 3],
            free_work_w: 0.,
            fixed_work_w: 0.,
            relief_w: 0.,
            force_l1_n: 0.,
            power_l1_w: 0.,
            min_scale: 1.,
            cells: 0,
            limited_cells: 0,
        };
        let mut relief = Total::default();
        let mut scatter = Scatter {
            m,
            forces: &mut self.next.velocity,
            wall: [Total::default(); 3],
        };
        for f in &mut *scatter.forces {
            f.fill(0.);
        }
        for k in 0..m.nz {
            for j in 0..m.ny {
                if cancelled() {
                    return Err(Error::Cancelled);
                }
                let mass = checked(m.dx * m.dz * m.h[j] * m.rho)?;
                for i in 0..m.nx {
                    let p = [i, j, k];
                    if m.solid(p) {
                        continue;
                    }
                    let point = stencil.point(p);
                    let nu = sst::evaluate(&point)
                        .map_err(|_| Error::ArithmeticFailure)?
                        .nu_t;
                    let at = |law| {
                        reynolds_stress(law, point.velocity_gradient, point.k, nu)
                            .map_err(|_| Error::ArithmeticFailure)
                    };
                    let linear = at(ReynoldsLaw::Linear)?;
                    let q = at(ReynoldsLaw::Qcr2000)?;
                    report.cells += 1;
                    report.limited_cells += usize::from(q.scale < 1.);
                    report.min_scale = report.min_scale.min(q.scale);
                    // 2 S*:S* written as normal differences and shears.
                    // Derive the expected work independently of the scatter.
                    let e2: f64 = (0..3)
                        .map(|d| {
                            let r = (d + 1) % 3;
                            let s = (d + 2) % 3;
                            let g = point.velocity_gradient;
                            (2. / 3.) * (g[d][d] - g[r][r]).powi(2) + (g[r][s] + g[s][r]).powi(2)
                        })
                        .sum();
                    relief.add(mass * (1. - q.scale) * nu * e2);
                    for a in Axis::ALL {
                        let d = a.index();
                        let delta = std::array::from_fn(|t| {
                            mass * (linear.raw_deviator[d][t] - q.scale * q.raw_deviator[d][t])
                        });
                        scatter.row(a, p, delta);
                    }
                }
            }
        }
        report.relief_w = relief.result()?;
        scatter.total(&self.current.velocity, &mut report, &mut cancelled)?;
        if cancelled() {
            return Err(Error::Cancelled);
        }
        Ok(report)
    }
}

#[cfg(test)]
mod tests;
