//! Shared fluxes for steady Picard and backward Euler solves.
use super::{
    Cell, ChannelForcing, ColumnReport, Error, LayerFlux, SstLayer, SstProduction, System, Total,
    checked, divide, finite, implicit, multiply, sst,
};

impl System {
    fn neighbours(&self, q: &[SstLayer], face: usize) -> (SstLayer, SstLayer) {
        let lo = if face == 0 {
            self.walls[0]
        } else {
            q[face - 1]
        };
        let hi = q.get(face).copied().unwrap_or(self.walls[1]);
        (lo, hi)
    }

    fn spacing(&self, face: usize) -> f64 {
        let lo = if face == 0 { 0. } else { self.width[face - 1] };
        let hi = self.width.get(face).copied().unwrap_or(0.);
        0.5 * lo + 0.5 * hi
    }

    fn gradient(&self, q: &[SstLayer], i: usize, get: impl Fn(SstLayer) -> f64) -> f64 {
        let slope = |f| {
            let (a, b) = self.neighbours(q, f);
            (get(b) - get(a)) / self.spacing(f)
        };
        0.5 * slope(i) + 0.5 * slope(i + 1)
    }

    pub(super) fn coefficients(&mut self, faces: &[f64], q: &[SstLayer]) -> Result<(), Error> {
        for (i, v) in q.iter().enumerate() {
            let d = faces[i].min(self.height - faces[i + 1]) + 0.5 * self.width[i];
            let (t, production, _) = sst::evaluate_source(&sst::SstPoint {
                nu: self.nu,
                density: self.rho,
                wall_distance: d,
                k: v.k,
                omega: v.omega,
                velocity_gradient: [[0., self.gradient(q, i, |x| x.u), 0.], [0.; 3], [0.; 3]],
                grad_k: [0., self.gradient(q, i, |x| x.k), 0.],
                grad_omega: [0., self.gradient(q, i, |x| x.omega), 0.],
            })
            .map_err(|_| Error::ArithmeticFailure)?;
            self.cells[i] = Cell {
                viscosity: checked(self.nu + t.nu_t)?,
                diffusivity: [t.k_diffusivity, t.omega_diffusivity],
                sink: [
                    multiply(sst::BETA_STAR, v.omega)?,
                    divide(t.omega_destruction - t.cross_diffusion.min(0.), v.omega)?,
                ],
                cross: t.cross_diffusion.max(0.),
                production,
                source: [0.; 2],
            };
        }
        let n = q.len();
        self.conductance[0] = [divide(self.nu, self.spacing(0))?; 3];
        self.conductance[n] = [divide(self.nu, self.spacing(n))?; 3];
        for i in 1..n {
            let a = self.cells[i - 1];
            let b = self.cells[i];
            let lo = self.width[i - 1];
            let hi = self.width[i];
            let d = self.spacing(i);
            // Momentum uses resistances in series. The scalar coefficients
            // interpolate to the face, consistent with uniform-grid SST.
            let scalar = |j: usize| {
                divide(
                    (0.5 * hi / d) * a.diffusivity[j] + (0.5 * lo / d) * b.diffusivity[j],
                    d,
                )
            };
            self.conductance[i] = [
                divide(1., 0.5 * lo / a.viscosity + 0.5 * hi / b.viscosity)?,
                scalar(0)?,
                scalar(1)?,
            ];
        }
        Ok(())
    }

    fn strain(&self, q: &[SstLayer], i: usize) -> f64 {
        if self.production == SstProduction::CellGradient {
            return self.gradient(q, i, |x| x.u).powi(2);
        }
        // With H the harmonic face viscosity and h_i the cell width,
        // sum_i h_i νt_i H/(2 νeff_i) = (H-ν) * centre spacing.
        // This identity also gives the omega source as k tends to zero.
        let mut strain = 0.;
        for f in [i, i + 1] {
            if f > 0 && f < q.len() {
                let d = self.spacing(f);
                let ratio = self.conductance[f][0] * d / self.cells[i].viscosity;
                strain += 0.5 * ratio * ((q[f].u - q[f - 1].u) / d).powi(2);
            }
        }
        strain
    }

    pub(super) fn sources(&mut self, q: &[SstLayer]) -> Result<(), Error> {
        for i in 0..q.len() {
            let value = checked(self.strain(q, i))?;
            let c = &mut self.cells[i];
            c.source = c.production.rates(value);
            c.source[1] = checked(c.source[1] + c.cross)?;
            checked(c.source[0])?;
        }
        Ok(())
    }

    pub(super) fn flux(&self, q: &[SstLayer], i: usize) -> LayerFlux {
        let (a, b) = self.neighbours(q, i);
        let [u, k, w] = self.conductance[i];
        LayerFlux {
            shear_pa: self.rho * (u * (b.u - a.u)),
            k_flux: k * (a.k - b.k),
            omega_flux: w * (a.omega - b.omega),
        }
    }

    fn mean(&self, u: impl Iterator<Item = f64>) -> Result<f64, Error> {
        let mut sum = Total::default();
        for (v, &h) in u.zip(&self.width) {
            sum.add(v * h);
        }
        divide(sum.result()?, self.height)
    }

    pub(super) fn update(
        &mut self,
        old: &[SstLayer],
        next: &mut [SstLayer],
        scratch: &mut [f64],
        rate: f64,
        drive: ChannelForcing,
    ) -> Result<f64, Error> {
        let n = old.len();
        let (diag, rest) = scratch.split_at_mut(n);
        let (rhs, rest) = rest.split_at_mut(n);
        let (solution, rest) = rest.split_at_mut(n);
        let (response, rest) = rest.split_at_mut(n);
        let (links, tmp) = rest.split_at_mut(n);
        let links = &mut links[..n - 1];
        let mut acceleration = match drive {
            ChannelForcing::Acceleration(v) if v.is_finite() => v,
            ChannelForcing::BulkSpeed(v) if v.is_finite() => 0.,
            _ => return Err(Error::InvalidSettings),
        };
        for component in 0..3 {
            for (i, v) in old.iter().enumerate() {
                let (previous, source, sink) = if component == 0 {
                    (v.u, acceleration, 0.)
                } else {
                    let j = component - 1;
                    (
                        [v.k, v.omega][j],
                        self.cells[i].source[j],
                        self.cells[i].sink[j],
                    )
                };
                let h = self.width[i];
                diag[i] = multiply(h, rate + sink)?;
                rhs[i] = finite(h * (rate * previous + source))?;
                if i > 0 {
                    links[i - 1] = self.conductance[i][component];
                }
            }
            for (row, f, wall) in [(0, 0, self.walls[0]), (n - 1, n, self.walls[1])] {
                let c = self.conductance[f][component];
                diag[row] += c;
                if component == 2 {
                    rhs[row] += c * wall.omega;
                }
            }
            implicit::solve(diag, links, rhs, solution, tmp)?;
            if component == 0 {
                if let ChannelForcing::BulkSpeed(target) = drive {
                    // The uniform drive is a single unknown. Include the
                    // implicit wall response in the bulk-flow constraint.
                    implicit::solve(diag, links, &self.width, response, tmp)?;
                    acceleration = divide(
                        target - self.mean(solution.iter().copied())?,
                        self.mean(response.iter().copied())?,
                    )?;
                    for (u, r) in solution.iter_mut().zip(response.iter()) {
                        *u = finite(acceleration.mul_add(*r, *u))?;
                    }
                }
                for (q, &u) in next.iter_mut().zip(solution.iter()) {
                    q.u = u;
                }
                self.sources(next)?;
            } else {
                for (q, &x) in next.iter_mut().zip(solution.iter()) {
                    if component == 1 {
                        q.k = x;
                    } else {
                        q.omega = x;
                    }
                }
            }
        }
        if !next.iter().all(|q| q.valid()) {
            return Err(Error::ArithmeticFailure);
        }
        Ok(acceleration)
    }

    pub(super) fn audit(
        &self,
        old: &[SstLayer],
        q: &[SstLayer],
        rate: f64,
        a: f64,
        drive: ChannelForcing,
        iterations: usize,
    ) -> Result<ColumnReport, Error> {
        let mut worst = 0_f64;
        let mut compare = |error: f64, scale: f64| -> Result<(), Error> {
            let scale = finite(scale)?;
            let residual = if scale == 0. {
                error.abs()
            } else {
                error.abs() / scale
            };
            worst = worst.max(finite(residual)?);
            Ok(())
        };
        let bulk = self.mean(q.iter().map(|v| v.u))?;
        if let ChannelForcing::BulkSpeed(target) = drive {
            compare(
                bulk - target,
                target.abs().max(self.mean(q.iter().map(|v| v.u.abs()))?),
            )?;
        }
        let mut loss = Total::default();
        let mut molecular = Total::default();
        let mut uncapped = Total::default();
        let mut gain = Total::default();
        let mut lower = self.flux(q, 0);
        let bottom = lower.shear_pa;
        for i in 0..=q.len() {
            let (left, right) = self.neighbours(q, i);
            let du = right.u - left.u;
            loss.add(self.conductance[i][0] * du * du);
            molecular.add(self.nu / self.spacing(i) * du * du);
            if i == q.len() {
                break;
            }
            let h = self.width[i];
            let cell = self.cells[i];
            uncapped.add(h * cell.production.nu_t * self.strain(q, i));
            gain.add(h * cell.source[0]);
            let upper = self.flux(q, i + 1);
            let transfers = |f: LayerFlux| [-f.shear_pa / self.rho, f.k_flux, f.omega_flux];
            let low = transfers(lower);
            let high = transfers(upper);
            let values = |v: SstLayer| [v.u, v.k, v.omega];
            for j in 0..3 {
                let from = values(old[i])[j];
                let to = values(q[i])[j];
                let (s, d) = if j == 0 {
                    (a, 0.)
                } else {
                    (cell.source[j - 1], cell.sink[j - 1] * to)
                };
                let balance = high[j] - low[j] + h * (rate * (to - from) + d - s);
                let scale = high[j].abs()
                    + low[j].abs()
                    + h * (rate * (to.abs() + from.abs()) + d + s.abs());
                compare(balance, scale)?;
            }
            lower = upper;
        }
        Ok(ColumnReport {
            acceleration_m_s2: a,
            bulk_m_s: bulk,
            iterations,
            relative_residual: worst,
            wall_shear_pa: [bottom, -lower.shear_pa],
            strain_work: divide(loss.result()?, self.height)?,
            molecular_work: divide(molecular.result()?, self.height)?,
            uncapped_production: divide(uncapped.result()?, self.height)?,
            k_production: divide(gain.result()?, self.height)?,
        })
    }
}
