//! Span averages of the XY edge quantities applied on the accepted interval.
//! Positive advection carries axial momentum in the +Y direction.
use super::{Case, Flow, Result, Write};

pub(super) const HEADER: &str = "step,time,x,j,y,du_dy_s,dv_dx_s,nu_t_m2_s,molecular_pa,modeled_pa,total_pa,advective_pa,centered_pa";

impl Case {
    pub(super) fn shear(
        &self,
        flow: &Flow,
        step: u64,
        time: f64,
        stations: &[f64],
        out: &mut impl Write,
    ) -> Result<()> {
        for &x in stations {
            let i = self.section(x);
            let floor = if x == 0. { self.input.height } else { 0 };
            for j in floor + 1..self.input.u.len() {
                let mut mean = [0.; 8];
                for k in 0..self.nz {
                    let s = flow
                        .xy_shear([i, j, k])
                        .ok_or("missing accepted XY shear sample")?;
                    // Average the solver's local products, preserving
                    // correlations between velocity and stress coefficients.
                    for (sum, value) in mean.iter_mut().zip([
                        s.du_dy_s,
                        s.dv_dx_s,
                        s.nu_t_m2_s,
                        s.molecular_pa,
                        s.modeled_pa,
                        s.total_pa,
                        s.advective_pa,
                        s.centered_pa,
                    ]) {
                        *sum += value / self.nz as f64;
                    }
                }
                write!(out, "{step},{time},{x},{j},{}", self.input.y[j])?;
                for value in mean {
                    if !value.is_finite() {
                        return Err("nonfinite XY shear mean".into());
                    }
                    write!(out, ",{value}")?;
                }
                writeln!(out)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Axis, Mode, STATIONS, Tables, check,
        tests::{case, rows},
    };

    #[test]
    fn donor_shear_averages_signed_momentum_flux_before_span_cancellation() -> Result<()> {
        let c = case(Mode::Donor, 0.02)?;
        let mut flow = c.flow()?;
        let nx = c.nx();
        let ny = c.input.u.len();
        let i = 5 * c.x_per_h;
        let j = c.input.height;
        // At x/H=1 the disturbance moves equal volumes up and down.
        // The lower donor is still, while the upper one moves downstream.
        let v = flow.velocity(Axis::Y);
        let mut mean = 0.;
        let mut downward = 0.;
        for k in 0..c.nz {
            let edge = i + nx * (j + (ny + 1) * k);
            let speed = 0.5 * (v[edge - 1] + v[edge]);
            mean += speed / c.nz as f64;
            downward += speed.min(0.) / c.nz as f64;
        }
        check("mean vertical speed", mean, 0.)?;
        assert!(downward < 0.);
        let report = flow.advance(0.05, 1e-7, || false)?;
        let mut csv = Vec::new();
        writeln!(csv, "{HEADER}")?;
        c.shear(&flow, 1, report.time_s, &STATIONS, &mut csv)?;
        let table = rows(&csv);
        let row = &table[j - 1];
        check("donor momentum", row[11], downward * c.input.u[j])?;
        check("centered momentum", row[12], 0.)?;
        Ok(())
    }

    #[test]
    fn shear_uses_profile_clock_and_all_interior_edges_on_a_graded_mesh() -> Result<()> {
        let mut c = case(Mode::Limited, 0.02)?;
        c.x_per_h = 2;
        c.nz = 5;
        c.dt_max = 0.1;
        let mut flow = c.flow()?;
        let mut tables = Tables::<Vec<u8>>::default();
        c.march(&mut flow, &mut tables, None)?;
        assert_eq!(
            std::str::from_utf8(&tables.shear)?.lines().next(),
            Some(HEADER)
        );
        let profiles = rows(&tables.profiles);
        let table = rows(&tables.shear);
        let ny = c.input.u.len();
        assert_eq!(table.len(), c.samples as usize * STATIONS.len() * (ny - 1));
        for (index, row) in table.iter().enumerate() {
            let section = index / (ny - 1);
            let x = STATIONS[section % STATIONS.len()];
            let j = 1 + index % (ny - 1);
            assert_eq!(row.len(), 13);
            assert_eq!(&row[..3], &profiles[section * ny][..3]);
            assert_eq!(&row[2..5], &[x, j as f64, c.input.y[j]]);
            check("total shear", row[10], row[8] + row[9])?;
            if row[1] == f64::from(c.samples) {
                let mut sums = [0.; 8];
                for k in 0..c.nz {
                    let q = flow.xy_shear([(4 + x as usize) * c.x_per_h, j, k]).unwrap();
                    sums[0] += q.du_dy_s;
                    sums[1] += q.dv_dx_s;
                    sums[2] += q.nu_t_m2_s;
                    sums[3] += q.molecular_pa;
                    sums[4] += q.modeled_pa;
                    sums[5] += q.total_pa;
                    sums[6] += q.advective_pa;
                    sums[7] += q.centered_pa;
                }
                for (&actual, expected) in row[5..].iter().zip(sums) {
                    check("span average", actual, expected / c.nz as f64)?;
                }
            }
        }
        Ok(())
    }
}
