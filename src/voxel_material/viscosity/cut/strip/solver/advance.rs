//! Lie splitting. First advance the remaining explicit rows, then the
//! coupled wall columns. No velocity is both a primary and a transverse
//! sample. All columns see the same frozen transverse velocity.
use super::*;

// A temporary velocity shift from the sampled to the initial frame,
// followed by dt times acceleration at the two Radau nodes, in m/s.
pub(in crate::voxel_material) type Source<'a> =
    dyn Fn(usize, usize) -> Result<(f64, [f64; 2]), Error> + 'a;

#[derive(Default)]
struct Energy {
    old_modes: f64,
    new_modes: f64,
    mean_change: f64,
    loss: f64,
    correction: f64,
    damping: f64,
    scale: f64,
    source: f64,
    reset: f64,
    work: crate::voxel_material::viscosity::WorkRoundoff,
}

impl Energy {
    // A uniform translation of one parent changes no fine deviations.
    // Its work is the mean impulse times the mean of the two velocities.
    fn translate(&mut self, mass: f64, u: f64, du: f64) -> Result<f64, Error> {
        let new = viscous_value(u + du)?;
        self.reset += self.work.weighted_product(mass, du, u + 0.5 * du)?;
        self.scale += self
            .work
            .weighted_product(mass, du.abs(), u.abs() + 0.5 * du.abs())?;
        Ok(new)
    }
}

pub(super) fn transverse_mass(s: &State, n: usize, index: usize) -> Result<f64, Error> {
    let axis = Axis::ALL[n];
    let [x, y, _] = s.grid.face_counts(axis);
    let p = [index % x, (index / x) % y, index / x / y];
    let m = face_mass(s, &s.liquid_fraction, axis, p)?;
    if m <= 0. {
        return Err(Error::GeometryMismatch);
    }
    Ok(m)
}

impl WallStrips {
    // Jensen on the interpolated transverse slope followed by
    // (a-b)^2 <= 2(a^2+b^2) bounds the mass-scaled Gram matrix.
    // The sum of centre distances times the weights of one coarse
    // interface is exactly half the sum of its two parent depths.
    fn transverse_bound(&self, s: &State, ws: &mut Workspace) -> Result<f64, Error> {
        let h = s.grid.spacing();
        for line in &self.layout.lines {
            for index in line.normal.iter().flatten() {
                ws.row_bound[line.n][*index] = 0.;
            }
        }
        let mut bound = 0_f64;
        for line in &self.layout.lines {
            let ht = h[line.t];
            let rate = divide(
                self.scratch.mu,
                multiply(self.scratch.rho, multiply(ht, ht)?)?,
            )?;
            for (j, pair) in line.normal.iter().enumerate() {
                let coefficient = multiply(rate, checked(line.mass_kg[j] + line.mass_kg[j + 1])?)?;
                for &index in pair {
                    let value = &mut ws.row_bound[line.n][index];
                    *value =
                        checked(*value + divide(coefficient, transverse_mass(s, line.n, index)?)?)?;
                    bound = bound.max(*value);
                }
            }
        }
        // Allow for rounded layer widths and interpolants.
        multiply(bound, 1. + 1024. * f64::EPSILON)
    }

    fn substep(
        &mut self,
        s: &mut State,
        ws: &mut Workspace,
        dt: f64,
        cancelled: &mut impl FnMut() -> bool,
        mut observe: impl FnMut(usize, usize, usize, f64),
        source: Option<&Source<'_>>,
    ) -> Result<Energy, Error> {
        let h = s.grid.spacing();
        let profiles = s.strips.as_mut().ok_or(Error::GeometryMismatch)?;
        let (heads, mut rest) = profiles.deviations.split_at_mut(self.plan.prefix_len());
        let mut energy = Energy::default();
        for line in &self.layout.lines {
            for &f in line.normal.iter().flatten() {
                ws.ku[line.n][f] = 0.;
            }
        }
        for (i, line) in self.layout.lines.iter().enumerate() {
            if i % 128 == 0 && cancelled() {
                return Err(Error::Cancelled);
            }
            let (n, t) = (line.n, line.t);
            let a = area(h, n);
            let strip = &mut self.scratch;
            strip.reset(self.plan.resolution(i).parents(line, h, strip.rho)?)?;
            let old = line.faces.map(|f| s.velocity[t][f]);
            let head = heads.get_mut(i);
            let count = if head.is_some() {
                // Skip the separately stored first mode and the unsplit
                // fourth parent. Its mean still enters the impulse balance.
                strip.layers.len() - 2
            } else {
                self.plan.longest
            };
            let values = rest.split_off_mut(..count).ok_or(Error::GeometryMismatch)?;
            let previous = head.as_deref().into_iter().chain(values.iter());
            for (l, &v) in strip.layers.iter_mut().zip(previous) {
                l.deviation = v;
                energy.old_modes += 0.5 * a * strip.rho * l.width * v * v;
            }
            let mut cross = [0.; 4];
            for (c, &[lo, hi]) in cross[1..].iter_mut().zip(&line.normal) {
                *c = line.sign * viscous_value((s.velocity[n][hi] - s.velocity[n][lo]) / h[t])?;
            }
            let mut reset = [0.; 4];
            let mut source_scale = 0.;
            let r = if let Some(source) = source {
                let mut initial = old;
                let mut increments = [[0.; 4]; 2];
                for (j, &face) in line.faces.iter().enumerate() {
                    let (shift, [first, end]) = source(t, face)?;
                    let mass = line.mass_kg[j];
                    initial[j] = energy.translate(mass, old[j], shift)?;
                    increments[0][j] = first;
                    increments[1][j] = end;
                    let mean = viscous_value(0.75 * first + 0.25 * end)?;
                    reset[j] = viscous_value(-shift - mean)?;
                    source_scale += mass * (shift.abs() + 0.75 * first.abs() + 0.25 * end.abs());
                }
                strip.radau_forced(initial, cross, dt, increments)?
            } else {
                strip.radau(old, cross, dt)?
            };
            let mut balance = viscous_value(a * r.impulse)?;
            let mut scale = balance.abs() + source_scale;
            if source.is_some() {
                energy.source += energy.work.product(a, r.source_work)?;
                energy.scale += energy.work.product(a, r.source_scale)?;
            }
            for (j, &before) in old.iter().enumerate() {
                let mass = line.mass_kg[j];
                // Keep the resolved profile, but leave just the viscous
                // momentum increment for the outer transport/projection.
                let new = if reset[j] == 0. {
                    r.means[j]
                } else {
                    energy.translate(mass, r.means[j], reset[j])?
                };
                let change = new - before;
                balance += mass * change;
                scale += mass * (new.abs() + before.abs());
                energy.mean_change += 0.5 * mass * change * (new + before);
                energy.scale += mass * (new * new + before * before);
                if let Some(column) = self.source_changes.get_mut(i) {
                    column.0[j] = change;
                }
                observe(n, t, line.faces[j], change);
                s.velocity[t][line.faces[j]] = new;
            }
            // Include an absolute rounding allowance when the per-column
            // impulse is too small for a relative bound alone.
            let operations = 256 * strip.layers.len();
            let relative = crate::voxel_material::gamma(operations)? * scale;
            let budget = if relative.is_normal() {
                crate::voxel_material::upper(relative)?
            } else {
                viscous_value(relative.next_up() + f64::from_bits(operations as u64))?
            };
            if viscous_value(balance)?.abs() > budget {
                return Err(Error::Balance {
                    stage: "wall strip impulse",
                    actual: balance.abs(),
                    budget,
                });
            }
            for (l, v) in strip.layers.iter().zip(head.into_iter().chain(values)) {
                *v = viscous_value(l.deviation)?;
                energy.new_modes += 0.5 * a * strip.rho * l.width * l.deviation * l.deviation;
            }
            self.impulse[i] = viscous_value(self.impulse[i] + r.impulse)?;
            energy.loss += energy.work.product(a, r.dissipation)?;
            energy.damping += energy.work.product(a, r.damping)?;
            if r.work.tiny > 0. {
                // Convert the column's absolute error per area to joules.
                let bound = energy.work.product(a, r.work.tiny)?;
                energy.work.tiny = crate::voxel_material::upper(energy.work.tiny + bound)?;
            }
            for (k, (&[lo, hi], &j)) in line.normal.iter().zip(&r.transverse[1..]).enumerate() {
                let value = line.sign * viscous_value((a * j) / h[t])?;
                if let Some(column) = self.source_changes.get_mut(i) {
                    column.1[k] = value;
                }
                ws.ku[n][lo] = viscous_value(ws.ku[n][lo] + value)?;
                ws.ku[n][hi] = viscous_value(ws.ku[n][hi] - value)?;
            }
        }
        if !rest.is_empty() {
            return Err(Error::GeometryMismatch);
        }
        // Consume each shared impulse once. Accumulating all neighbours
        // before updating avoids dependence on the order of the columns.
        for line in &self.layout.lines {
            let n = line.n;
            for &f in line.normal.iter().flatten() {
                let j = std::mem::take(&mut ws.ku[n][f]);
                if j == 0. {
                    continue;
                }
                let mass = transverse_mass(s, n, f)?;
                let dv = s.viscous_ratio(j, mass)?;
                let old = s.velocity[n][f];
                let new = viscous_value(old + dv)?;
                energy.mean_change += 0.5 * mass * (new - old) * (old + new);
                energy.scale += mass * (new * new + old * old);
                energy.correction += 0.5 * j * dv;
                observe(n, n, f, new - old);
                s.velocity[n][f] = new;
            }
        }
        checked(energy.source)?;
        checked(energy.reset)?;
        checked(energy.scale)?;
        checked(energy.mean_change)?;
        checked(energy.old_modes)?;
        checked(energy.new_modes)?;
        checked(energy.correction)?;
        checked(energy.loss)?;
        checked(energy.damping)?;
        Ok(energy)
    }

    // Combine the fallback and integrated strip reactions at the actual
    // patch centroids. Use these same forces for the audit and summary.
    fn loads(
        &mut self,
        s: &State,
        dt: f64,
        report: &mut ViscosityReport,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<(), Error> {
        let cut = s.cut_cell_geometry().ok_or(Error::GeometryMismatch)?;
        let profiles = s.strips.as_ref().ok_or(Error::GeometryMismatch)?;
        let mut totals = super::super::super::ShearTotals::default();
        for ((wall, stress), &distance) in
            cut.walls().iter().zip(&mut self.shear).zip(&self.spacing)
        {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            let a = patch_area(wall)?;
            for c in profiles.contacts(wall.cell) {
                let value = &mut stress[c.component];
                *value = viscous_value(*value + 0.5 * (self.impulse[c.line] / dt))?;
            }
            let arm = std::array::from_fn(|d| wall.centroid_m[d] - cut.solid_centroid_m()[d]);
            let mut force = [0.; 3];
            for d in 0..3 {
                force[d] = viscous_value(stress[d] * a)?;
                report.wall_reaction.apply_with(
                    Axis::ALL[d],
                    force[d],
                    arm,
                    viscous_value,
                    |x, y| viscous_value(x * y),
                )?;
            }
            totals.add(
                s,
                wall,
                s.liquid_fraction[wall.cell],
                a,
                force,
                Some(distance),
            );
        }
        report.cut_wall_shear = totals.report();
        Ok(())
    }

    pub(in crate::voxel_material) fn apply(
        &mut self,
        ws: &mut Workspace,
        start: &State,
        s: &mut State,
        dt: f64,
        cancelled: impl FnMut() -> bool,
        observe: impl FnMut(usize, usize, usize, f64),
    ) -> Result<ViscosityReport, Error> {
        self.apply_with_source(ws, start, s, dt, cancelled, observe, None)
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(in crate::voxel_material) fn apply_forced(
        &mut self,
        ws: &mut Workspace,
        start: &State,
        s: &mut State,
        dt: f64,
        cancelled: impl FnMut() -> bool,
        observe: impl FnMut(usize, usize, usize, f64),
        source: &dyn Fn(usize, usize) -> Result<[f64; 2], Error>,
    ) -> Result<ViscosityReport, Error> {
        self.apply_with_source(
            ws,
            start,
            s,
            dt,
            cancelled,
            observe,
            Some(&|d, i| Ok((0., source(d, i)?))),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::voxel_material) fn apply_with_source(
        &mut self,
        ws: &mut Workspace,
        start: &State,
        s: &mut State,
        dt: f64,
        mut cancelled: impl FnMut() -> bool,
        observe: impl FnMut(usize, usize, usize, f64),
        source: Option<&Source<'_>>,
    ) -> Result<ViscosityReport, Error> {
        let cut = s.cut_cell_geometry().ok_or(Error::GeometryMismatch)?;
        for (i, (&f, &v)) in s
            .liquid_fraction
            .iter()
            .zip(cut.fluid_volumes())
            .enumerate()
        {
            if i % 4096 == 0 && cancelled() {
                return Err(Error::Cancelled);
            }
            if v > 0. && f != self.phase {
                return Err(Error::UnsupportedWallStrips);
            }
        }
        let accepted = start.strips.as_ref().ok_or(Error::GeometryMismatch)?;
        let candidate = s.strips.as_mut().ok_or(Error::GeometryMismatch)?;
        candidate.deviations.copy_from_slice(&accepted.deviations);
        self.impulse.fill(0.);
        let explicit = self.assemble(s, ws, &mut cancelled)?;
        let bound = explicit.max(self.transverse_bound(s, ws)?);
        let (mut report, _, _) =
            ws.advance_viscosity(s, dt, bound, Region::Whole, &mut cancelled)?;
        let e = self.substep(s, ws, dt, &mut cancelled, observe, source)?;
        let prescribed = checked(e.source + e.reset)?;
        let residual = checked(
            e.mean_change + e.new_modes - e.old_modes + e.loss + e.damping
                - e.correction
                - prescribed,
        )?;
        let scale =
            checked(e.scale + e.old_modes + e.new_modes + e.loss + e.damping + e.correction)?;
        // Each column solves one more layer than its inner profile.
        // Padded uniform profiles retain the original conservative bound.
        let operations = self
            .profile_scalars()
            .checked_add(self.columns())
            .and_then(|layers| layers.checked_mul(256))
            .ok_or(Error::CapacityOverflow)?;
        let budget = if e.work.tiny == 0. {
            roundoff(operations, scale)?
        } else {
            e.work.budget(operations, scale)?
        };
        if residual.abs() > budget || e.correction > 0.5 * e.loss + budget {
            return Err(Error::Balance {
                stage: "wall strip energy",
                actual: residual.abs().max(e.correction - 0.5 * e.loss),
                budget,
            });
        }
        report.strip_source_work_j = e.source;
        report.strip_reset_work_j = e.reset;
        report.prescribed_work_j = checked(report.prescribed_work_j + prescribed)?;
        report.kinetic_before = checked(report.kinetic_before + e.old_modes)?;
        report.arithmetic_budget = checked(report.arithmetic_budget + budget)?;
        report.dissipation = checked(report.dissipation + divide(e.loss, dt)?)?;
        report.explicit_correction_j = checked(report.explicit_correction_j + e.correction)?;
        report.implicit_damping_j = checked(report.implicit_damping_j + e.damping)?;
        report.kinetic_after = checked(report.kinetic_after + e.mean_change + e.new_modes)?;
        let net = checked(report.kinetic_after - report.kinetic_before - report.prescribed_work_j)?;
        report.identity_error = checked(
            net + multiply(dt, report.dissipation)? + report.implicit_damping_j
                - report.explicit_correction_j,
        )?
        .abs();
        if report.identity_error > report.arithmetic_budget || net > report.arithmetic_budget {
            return Err(Error::Balance {
                stage: "combined viscous energy",
                actual: report.identity_error.max(net),
                budget: report.arithmetic_budget,
            });
        }
        self.loads(s, dt, &mut report, &mut cancelled)?;
        Ok(report)
    }
}

#[cfg(test)]
mod tests;
