//! A positive semidefinite covariance with trace 2k has |Rij| <= k for
//! i != j. Opposite MAC shears can cancel in the cell tensor. Enforce
//! this necessary bound on each applied mixed row as well.
use super::{Edge, Error, Line, Mesh, N, finite};

#[cfg(test)]
mod tests;

pub(super) struct Applied {
    pub stress: f64,
    pub eddy: f64,
    pub viscosity: f64,
    pub retained: f64,
    pub limited: bool,
}

impl Edge {
    fn branch(self, nu: f64, s: f64) -> i8 {
        let modeled = (self.mu - nu).max(0.) * s + self.correction;
        if modeled > self.bound {
            1
        } else if modeled < -self.bound {
            -1
        } else {
            0
        }
    }

    // Keep the lagged commutator intact, including the work-free identity
    // at the previous velocity. Only reduce the dissipative part. Its
    // secant coefficient supplies the same work to k and omega.
    pub(super) fn applied(self, nu: f64, s: f64) -> Result<Applied, Error> {
        let eddy = (self.mu - nu).max(0.);
        let sign = self.branch(nu, s);
        if sign == 0 {
            return Ok(Applied {
                stress: self.mu * s + self.correction,
                viscosity: self.mu,
                eddy,
                retained: 1.,
                limited: false,
            });
        }
        let cap = f64::from(sign) * self.bound;
        let effective = finite((cap - self.correction) / s)?;
        let retained = finite(effective / eddy)?;
        if !(0. ..=1. + 16. * f64::EPSILON).contains(&retained) {
            return Err(Error::ArithmeticFailure);
        }
        Ok(Applied {
            stress: nu * s + cap,
            viscosity: nu + effective,
            eddy: effective,
            retained: retained.min(1.),
            limited: true,
        })
    }

    // Total stress is affine on each of the three branches. The clipped
    // branches retain positive molecular conductance.
    fn tangent(self, nu: f64, branch: i8) -> (f64, f64) {
        if branch == 0 {
            (self.mu, self.correction)
        } else {
            (nu, f64::from(branch) * self.bound)
        }
    }
}

impl Line {
    fn shear(&self, m: &Mesh, j: usize, u: &[f64]) -> f64 {
        (u[j] - u[j - 1]) / m.spacing_y(j) + self.edge[j - 1].cross
    }

    // An implicit line must use the limited traction in the solve itself.
    // Take the usual tridiagonal result unchanged when all rows fit.
    pub(super) fn limit_shear(&mut self, m: &Mesh, lo: usize) -> Result<(), Error> {
        if (lo + 1..m.ny).all(|j| self.edge[j - 1].branch(m.nu, self.shear(m, j, &self.out)) == 0) {
            return Ok(());
        }
        self.solve_bounded(m, lo)
    }

    #[inline(never)]
    fn solve_bounded(&mut self, m: &Mesh, lo: usize) -> Result<(), Error> {
        let original = self.rhs;
        let mut active = [0i8; N];
        // Newton solves on a piecewise linear monotone operator. A line
        // search below prevents cycling across opposite saturations.
        for _ in 0..64 {
            let previous = self.out;
            self.rhs = original;
            for j in lo + 1..m.ny {
                let e = self.edge[j - 1];
                let sign = e.branch(m.nu, self.shear(m, j, &previous));
                active[j - 1] = sign;
                let (mu, b) = e.tangent(m.nu, sign);
                self.link[j - 1] = mu / m.spacing_y(j);
                if sign != 0 {
                    let change = (mu - e.mu) * e.cross + (b - e.correction);
                    self.rhs[j - 1] += change;
                    self.rhs[j] -= change;
                }
            }
            self.solve(lo, m.ny)?;
            if (lo + 1..m.ny).all(|j| {
                let e = self.edge[j - 1];
                let s = self.shear(m, j, &self.out);
                let raw = (e.mu - m.nu).max(0.) * s + e.correction;
                let sign = e.branch(m.nu, s);
                sign == active[j - 1]
                    || ((sign == 0 || active[j - 1] == 0)
                        && (raw.abs() - e.bound).abs() <= 32. * f64::EPSILON * e.bound)
            }) {
                return Ok(());
            }
            // Along the Newton direction the directional derivative
            // increases strictly. The candidate at t=1 solves the affine
            // extension of the previous active set. Subtract its equation
            // so neither the base RHS nor the fixed traces enter here.
            let derivative = |t: f64| {
                let mut dot = 0.;
                for (i, &start) in previous.iter().enumerate().take(m.ny).skip(lo) {
                    let du = self.out[i] - start;
                    dot += (t - 1.) * self.diag[i] * du * du;
                }
                for j in lo + 1..m.ny {
                    let e = self.edge[j - 1];
                    let old = self.shear(m, j, &previous);
                    let end = self.shear(m, j, &self.out);
                    let s = old + t * (end - old);
                    let (a, b) = e.tangent(m.nu, e.branch(m.nu, s));
                    let (c, d) = e.tangent(m.nu, active[j - 1]);
                    dot += m.spacing_y(j) * (end - old) * (a * s + b - c * end - d);
                }
                finite(dot)
            };
            if derivative(1.)? > 0. {
                let (mut left, mut right) = (0., 1.);
                for _ in 0..48 {
                    let mid = 0.5 * (left + right);
                    if derivative(mid)? > 0. {
                        right = mid;
                    } else {
                        left = mid;
                    }
                }
                for (v, &start) in self.out[lo..m.ny].iter_mut().zip(&previous[lo..m.ny]) {
                    *v = start + right * (*v - start);
                }
            }
        }
        // Never publish a velocity from a different stress branch.
        Err(Error::ArithmeticFailure)
    }
}
