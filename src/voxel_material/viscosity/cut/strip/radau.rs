//! L-stable two-stage Radau IIA on the implicit tangential velocities.
//! With constant transverse strain the real two-stage system diagonalizes
//! into one complex tridiagonal solve and its conjugate. No extra profile
//! or iteration is required.
use super::{Advance, Error, Strip, checked, dot};
use crate::voxel_material::viscosity::viscous_value;
use std::f64::consts::SQRT_2;

#[cfg(test)]
mod tests;

impl<const N: usize> Strip<N> {
    pub(super) fn radau(
        &mut self,
        old: [f64; N],
        cross: [f64; N],
        dt: f64,
    ) -> Result<Advance<N>, Error> {
        self.solve_radau::<false>(old, cross, dt, [[0.; N]; 2])
    }

    // Each stage supplies dt times acceleration (m/s) per parent.
    // The prescribed impulse per unit area is M (3 du_1 + du_2) / 4.
    pub(super) fn radau_forced(
        &mut self,
        old: [f64; N],
        cross: [f64; N],
        dt: f64,
        increments: [[f64; N]; 2],
    ) -> Result<Advance<N>, Error> {
        if increments == [[0.; N]; 2] {
            return self.radau(old, cross, dt);
        }
        if increments.iter().flatten().any(|x| !x.is_finite()) {
            return Err(Error::ArithmeticFailure);
        }
        self.solve_radau::<true>(old, cross, dt, increments)
    }

    fn solve_radau<const FORCED: bool>(
        &mut self,
        old: [f64; N],
        cross: [f64; N],
        dt: f64,
        increments: [[f64; N]; 2],
    ) -> Result<Advance<N>, Error> {
        // A^-1 = [[3/2, 1/2], [-9/2, 5/2]]. For stages v,w form
        // x = v + i (v-w) sqrt(2)/4. Then (lambda M + dt K)x =
        // lambda M u + dt F, lambda = 2 + i sqrt(2).
        let factor = super::super::multiply(self.mu, dt)?;
        let mut previous = (0., 0.);
        let mut upper = (0., 0.);
        for i in 0..self.layers.len() {
            let (right, cr) = self.layers.get(i + 1).map_or((0., 0.), |l| {
                (factor / l.distance, dot(l.transverse, cross))
            });
            let l = &mut self.layers[i];
            let left = factor / l.distance;
            let mass = self.rho * l.width;
            let momentum = mass * (old[l.parent] + l.deviation);
            let mut rhs =
                2. * momentum + factor * (cr - dot(l.transverse, cross)) + left * previous.0;
            let mut rhs_im = SQRT_2 * momentum + left * previous.1;
            if FORCED {
                // Transform the two source samples with the same left
                // eigenvector as v,w. Equal stages give a real RHS shift.
                let first = increments[0][l.parent];
                let end = increments[1][l.parent];
                rhs += mass * first;
                rhs_im += mass * (first - end) * (SQRT_2 * 0.25);
            }
            let pivot = 2. * mass + right + left * (1. - upper.0);
            let pivot_im = SQRT_2 * mass - left * upper.1;
            // Scale the division to avoid squaring the diagonal.
            if !pivot.is_normal() || pivot <= 0. {
                return Err(Error::ArithmeticFailure);
            }
            let ratio = pivot_im / pivot;
            let denominator = pivot + ratio * pivot_im;
            if !denominator.is_normal() {
                return Err(Error::ArithmeticFailure);
            }
            l.upper = right / denominator;
            l.upper_im = -ratio * l.upper;
            l.speed = (rhs + ratio * rhs_im) / denominator;
            l.speed_im = (rhs_im - ratio * rhs) / denominator;
            previous = (l.speed, l.speed_im);
            upper = (l.upper, l.upper_im);
        }
        let mut next = (0., 0.);
        for l in self.layers.iter_mut().rev() {
            l.speed += l.upper * next.0 - l.upper_im * next.1;
            l.speed_im += l.upper * next.1 + l.upper_im * next.0;
            next = (l.speed, l.speed_im);
        }
        let mut result = Advance {
            means: [0.; N],
            impulse: 0.,
            transverse: [0.; N],
            dissipation: 0.,
            damping: 0.,
            source_work: 0.,
            source_scale: 0.,
            work: Default::default(),
        };
        let mut left = (0., 0.);
        for (i, l) in self.layers.iter_mut().enumerate() {
            let v = l.speed;
            let w = v - 2. * SQRT_2 * l.speed_im;
            if FORCED {
                // Each layer receives its parent's acceleration. Integrate
                // the velocity-source products before summing signed work.
                let mass = self.rho * l.width;
                for (stage, velocity, weight) in [(0, v, 0.75), (1, w, 0.25)] {
                    let du = increments[stage][l.parent];
                    let work = result.work.weighted_product(mass, du, velocity)?;
                    let term = result.work.product(weight, work)?;
                    result.source_work += term;
                    result.source_scale += term.abs();
                }
            }
            let transverse = dot(l.transverse, cross);
            let g1 = (v - left.0) / l.distance + transverse;
            let g2 = (w - left.1) / l.distance + transverse;
            let shear_impulse = factor * (0.75 * g1 + 0.25 * g2);
            if i == 0 {
                result.impulse = shear_impulse;
            }
            for (j, weight) in result.transverse.iter_mut().zip(l.transverse) {
                *j += weight * l.distance * shear_impulse;
            }
            // A tiny strain on a distant wall can be representable even
            // when its squared work underflows. Keep the ordinary order
            // for normal squares. For tiny squares apply the weight first
            // to recover any representable loss and bound the remainder.
            let weight = super::super::multiply(factor, l.distance)?;
            let (q1, q2) = (0.75 * g1 * g1, 0.25 * g2 * g2);
            result.dissipation += if (q1.is_normal() || g1 == 0.) && (q2.is_normal() || g2 == 0.) {
                result.work.product(weight, q1 + q2)?
            } else {
                result.work.square(0.75 * weight, g1, false)?
                    + result.work.square(0.25 * weight, g2, false)?
            };
            // diag(b)A + A^T diag(b) - bb^T = [1,-1]^T [1,-1]/16.
            let u = old[l.parent] + l.deviation;
            let defect = (v - u) + SQRT_2 * l.speed_im;
            let weighted = result.work.product(0.5 * self.rho * l.width, defect)?;
            result.damping += result.work.product(weighted, defect)?;
            left = (v, w);
            l.speed = w;
        }
        result.means = self.restrict();
        checked(result.dissipation)?;
        checked(result.damping)?;
        viscous_value(result.source_work)?;
        checked(result.source_scale)?;
        viscous_value(result.impulse)?;
        for value in result.means.into_iter().chain(result.transverse) {
            viscous_value(value)?;
        }
        Ok(result)
    }
}
