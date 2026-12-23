//! Each mixed strain is one row. Interpolate onto the fine edge and
//! scatter the force with the transpose of that very same row.
use super::{Dof, Error, Level, Pair, checked, divide, multiply, upper};

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

type Point = [usize; 3];

struct Terms<const N: usize> {
    values: [Dof; N],
    len: usize,
}

impl<const N: usize> Terms<N> {
    fn new() -> Self {
        Self {
            values: [super::super::EMPTY; N],
            len: 0,
        }
    }

    fn add(&mut self, level: &Level<'_>, a: usize, p: Point, c: f64) -> Result<(), Error> {
        let sample = level.region.sample(level.state, a, p, c)?;
        self.values[self.len] = sample;
        self.len += 1;
        Ok(())
    }

    fn slice(&self) -> &[Dof] {
        &self.values[..self.len]
    }
}

// A flat edge uses at most four coarse endpoints times three axial
// samples, plus three child velocities. At a corner each of the two
// derivatives uses one coarse endpoint and one child velocity.
struct Row {
    coarse: Terms<12>,
    fine: Terms<3>,
}

impl Row {
    // Differentiate u_a across a refinement plane normal to b. The
    // fine edge q is at faces in a,b and at a cell centre in c.
    fn cross(&mut self, pair: &Pair<'_>, q: Point, a: usize, b: usize) -> Result<f64, Error> {
        let c = 3 - a - b;
        let h = pair.coarse.state.grid.spacing();
        let width = multiply(0.75, h[b])?;
        let high = q[b] != 0;
        let scale = divide(if high { -1. } else { 1. }, width)?;
        let mut f = q;
        f[b] -= usize::from(high);
        self.fine.add(&pair.fine, a, f, scale)?;

        let mut p = std::array::from_fn(|d| pair.block.lower()[d] + q[d] / 2);
        p[b] -= usize::from(!high);
        let odd = q[a] % 2;
        if pair.cubic && odd == 1 {
            // For a periodic slab the four neighbours are active even
            // across the seam. Linear interpolation here adds H_a² u_aa/8
            // to the midpoint speed before division by the normal width.
            // The cubic weights sum to one. Keep all signed coefficients
            // in the same strain row for the transpose and absolute bound.
            let topology = pair.coarse.state.periodic;
            let n = pair.coarse.state.grid.counts()[a];
            let left = p[a];
            let right = topology.next(a, left, n);
            for (i, factor) in [
                (topology.previous(a, left, n), -1. / 16.),
                (left, 9. / 16.),
                (right, 9. / 16.),
                (topology.next(a, right, n), -1. / 16.),
            ] {
                let mut sample = p;
                sample[a] = i;
                let weight = multiply(-scale, factor)?;
                self.interpolate(&pair.coarse, a, c, sample, weight, q[c] % 2 == 1)?;
            }
            return Ok(width);
        }
        for end in 0..=odd {
            let mut sample = p;
            sample[a] += end;
            let weight = if odd == 1 { -0.5 * scale } else { -scale };
            self.interpolate(&pair.coarse, a, c, sample, weight, q[c] % 2 == 1)?;
        }
        Ok(width)
    }

    // At +/- H_c/4 use opposite increments from the same fixed slope.
    // The pair averages to its parent value even at a physical end.
    fn interpolate(
        &mut self,
        level: &Level<'_>,
        a: usize,
        c: usize,
        p: Point,
        weight: f64,
        positive: bool,
    ) -> Result<(), Error> {
        let n = level.state.grid.counts()[c];
        let topology = level.state.periodic;
        let mut lo = p;
        let mut hi = p;
        if p[c] > 0 || topology.0[c] {
            lo[c] = topology.previous(c, p[c], n);
        }
        if p[c] + 1 < n || topology.0[c] {
            hi[c] = topology.next(c, p[c], n);
        }
        let fraction = if lo == p || hi == p { 0.25 } else { 0.125 };
        let slope = multiply(weight, if positive { fraction } else { -fraction })?;
        let mut center = weight;
        if lo == p {
            center = checked(center - slope)?;
        } else {
            self.coarse.add(level, a, lo, -slope)?;
        }
        if hi == p {
            center = checked(center + slope)?;
        } else {
            self.coarse.add(level, a, hi, slope)?;
        }
        self.coarse.add(level, a, p, center)
    }

    // The fine ledger owns this quadrature point. The active coarse
    // work enters both ledgers with opposite signs. A prescribed
    // physical endpoint contributes only to the prescribed work.
    fn scatter(&self, pair: &mut Pair<'_>, weight: f64) -> Result<(), Error> {
        let mut strain = 0.;
        let mut absolute = 0.;
        let mut alpha_sum = 0.;
        for (level, terms) in [
            (&pair.coarse, self.coarse.slice()),
            (&pair.fine, self.fine.slice()),
        ] {
            for term in terms {
                let part = multiply(
                    term.coefficient,
                    level.state.velocity[term.axis][term.index],
                )?;
                strain = checked(strain + part)?;
                absolute = upper(absolute + part.abs())?;
                if term.mass > 0. {
                    alpha_sum = upper(alpha_sum + alpha(term)?)?;
                }
            }
        }
        let w = &mut pair.fine.stress;
        let loss = w.power_roundoff.square(weight, strain, false)?;
        pair.shear = checked(pair.shear + loss)?;
        w.dissipation = checked(w.dissipation + loss)?;
        let scale = w.power_roundoff.square(weight, absolute, true)?;
        let mut coarse_work = 0.;
        let mut boundary_work = 0.;
        for (outer, level, terms) in [
            (true, &mut pair.coarse, self.coarse.slice()),
            (false, &mut pair.fine, self.fine.slice()),
        ] {
            for term in terms {
                let a = term.axis;
                let i = term.index;
                let force = multiply(multiply(weight, term.coefficient)?, strain)?;
                let stress = &mut level.stress;
                if outer || term.mass == 0. {
                    let power = stress
                        .power_roundoff
                        .product(force, level.state.velocity[a][i])?;
                    if term.mass == 0. {
                        boundary_work = checked(boundary_work + power)?;
                        continue;
                    }
                    coarse_work = checked(coarse_work + power)?;
                } else {
                    pair.force[a] = checked(pair.force[a] - force)?;
                }
                stress.ku[a][i] = checked(stress.ku[a][i] + force)?;
                let bound = upper(multiply(
                    upper(multiply(weight, alpha(term)?)?)?,
                    alpha_sum,
                )?)?;
                stress.row_bound[a][i] = upper(stress.row_bound[a][i] + bound)?;
            }
        }
        pair.boundary_power = checked(pair.boundary_power + boundary_work)?;
        pair.coarse.exchange_power(-coarse_work, scale)?;
        pair.fine
            .exchange_power(checked(coarse_work + boundary_work)?, scale)
    }
}

fn alpha(term: &Dof) -> Result<f64, Error> {
    upper(divide(
        term.coefficient.abs(),
        term.mass.sqrt().next_down(),
    )?)
}

impl Pair<'_> {
    pub(super) fn mixed(&mut self, cancelled: &mut impl FnMut() -> bool) -> Result<(), Error> {
        let state = &self.fine.state;
        let mu = checked(
            state
                .materials
                .viscosity(self.coarse.state.liquid_fraction()[0]),
        )?;
        if mu == 0. {
            return Ok(());
        }
        let n = state.grid.counts();
        let h = state.grid.spacing();
        let periodic = state.periodic;
        let artificial = state.refinement_axes();
        for b in 0..3 {
            if !artificial[b] {
                continue;
            }
            for a in 0..3 {
                if a == b {
                    continue;
                }
                let c = 3 - a - b;
                for plane in [0, n[b]] {
                    for k in 0..n[c] {
                        if cancelled() {
                            return Err(Error::Cancelled);
                        }
                        for i in 0..=n[a] {
                            let corner = artificial[a] && (i == 0 || i == n[a]);
                            if corner {
                                // The other plane visits the same edge.
                                if a < b {
                                    continue;
                                }
                            } else if !periodic.active_face(a, i, n[a]) {
                                continue;
                            }
                            let mut q = [0; 3];
                            q[a] = i;
                            q[b] = plane;
                            q[c] = k;
                            let mut row = Row {
                                coarse: Terms::new(),
                                fine: Terms::new(),
                            };
                            let db = row.cross(self, q, a, b)?;
                            let da = if corner {
                                row.cross(self, q, b, a)?
                            } else {
                                let mut low = q;
                                low[a] = periodic.previous(a, i, n[a]);
                                let scale = divide(1., h[a])?;
                                row.fine.add(&self.fine, b, low, -scale)?;
                                row.fine.add(&self.fine, b, q, scale)?;
                                h[a]
                            };
                            // At a double corner both spans are 3H/4.
                            // This counts one 9/16 parent cross-section
                            // after the hanging edges take their shares.
                            row.scatter(self, multiply(mu, multiply(h[c], multiply(da, db)?)?)?)?;
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
