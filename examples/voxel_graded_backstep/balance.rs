//! Stream the X momentum change and signed impulses on the lower wake.
//! The centered alternative and the upward volume do not enter the sum.
use super::{Balance, Case, Flow, Result, Write, check};
use rheon::voxel_material::layered::XRegion;

pub(super) const HEADER: &str = "step,time,dt,x0,x1,j,y,before_ns,after_ns,left_advective_ns,right_advective_ns,left_pressure_ns,right_pressure_ns,left_normal_ns,right_normal_ns,top_advection_ns,top_molecular_ns,top_modeled_ns,wall_ns,top_centered_ns,top_volume_m3,residual_ns";
pub(super) const REGIONS: [(f64, f64); 2] = [(4., 6.), (6., 10.)];
pub(super) const SECTIONS: [(f64, f64); 3] = [(4., 5.), (5., 5.5), (5.5, 6.)];

impl Case {
    // Use the same station coordinates as profiles.csv. The mesh origin
    // is 4 H upstream of the lip. Each top is an actual layer boundary.
    fn regions(&self, intervals: &[(f64, f64)]) -> impl Iterator<Item = (f64, f64, XRegion)> {
        intervals.iter().copied().flat_map(|(x0, x1)| {
            let start = self.section(x0);
            let end = self.section(x1);
            (1..=self.input.height).map(move |top| (x0, x1, XRegion { start, end, top }))
        })
    }

    pub(super) fn enable_balance(&self, flow: &mut Flow) -> Result<()> {
        let mut regions: Vec<_> = self
            .regions(&REGIONS)
            .map(|(_, _, region)| region)
            .collect();
        if self.options.balance == Balance::Stations {
            regions.extend(self.regions(&SECTIONS).map(|(_, _, region)| region));
        }
        flow.enable_x_balance(&regions)?;
        Ok(())
    }

    pub(super) fn balance(
        &self,
        flow: &Flow,
        step: u64,
        time: f64,
        dt: f64,
        intervals: &[(f64, f64)],
        out: &mut impl Write,
    ) -> Result<()> {
        for (x0, x1, region) in self.regions(intervals) {
            let j = region.top;
            let b = flow
                .x_balance(region)
                .ok_or("missing accepted wake momentum balance")?;
            let residual = b.residual_ns();
            check("wake momentum", residual, 0.)?;
            write!(out, "{step},{time},{dt},{x0},{x1},{j},{}", self.input.y[j])?;
            for value in [
                b.before_ns,
                b.after_ns,
                b.advective_ns[0],
                b.advective_ns[1],
                b.pressure_ns[0],
                b.pressure_ns[1],
                b.normal_ns[0],
                b.normal_ns[1],
                b.top_advection_ns,
                b.top_molecular_ns,
                b.top_modeled_ns,
                b.wall_ns,
                b.top_centered_ns,
                b.top_volume_m3,
                residual,
            ] {
                if !value.is_finite() {
                    return Err("nonfinite wake momentum diagnostic".into());
                }
                write!(out, ",{value}")?;
            }
            writeln!(out)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Mode, Replay, Tables,
        tests::{case, rows},
    };

    #[test]
    fn every_accepted_interval_closes_on_nested_wake_regions_and_replays() -> Result<()> {
        let mut c = case(Mode::Limited, 0.02)?;
        c.x_per_h = 2;
        c.options.balance = Balance::Regions;
        let mut flow = c.flow()?;
        let mut tables = Tables {
            balance: Some(Vec::new()),
            ..Tables::default()
        };
        c.march(&mut flow, &mut tables, None)?;
        let history = rows(&tables.budgets);
        assert!(history[0][3] > 1., "exercise an adaptive retry");
        let csv = tables.balance.as_ref().unwrap();
        assert_eq!(std::str::from_utf8(csv)?.lines().next(), Some(HEADER));
        let walls = rows(&tables.walls);
        let rows = rows(csv);
        assert_eq!(rows.len(), history.len() * 4);
        let mut previous = [0.; 4];
        for (step, block) in history.iter().zip(rows.chunks_exact(4)) {
            for (index, row) in block.iter().enumerate() {
                assert_eq!(row.len(), 22);
                assert_eq!(row[..3], step[..3]);
                assert_eq!(row[3..5], if index < 2 { [4., 6.] } else { [6., 10.] });
                assert_eq!(
                    row[5..7],
                    if index % 2 == 0 { [1., 0.15] } else { [2., 1.] }
                );
                check("storage continuity", row[7], previous[index])?;
                previous[index] = row[8];
                check("X momentum", row[8] - row[7], row[9..19].iter().sum())?;
                check("residual", row[21], 0.)?;
                // The wall table gives the opposite force on the solid
                // and samples just the last interval of each second.
                if row[1].fract() == 0. {
                    let shear: f64 = walls
                        .iter()
                        .filter(|w| w[0] == row[0] && (row[3]..row[4]).contains(&w[3]))
                        .map(|w| w[6])
                        .sum();
                    check("floor impulse", row[18], -shear * c.span * row[2] / 2.)?;
                }
                if index < 2 {
                    for right in [10, 12, 14] {
                        check("shared section", row[right], -block[index + 2][right - 1])?;
                    }
                }
            }
        }
        // Check the physical station indices and the column mapping
        // against the final accepted interval.
        let b = flow
            .x_balance(XRegion {
                start: 20,
                end: 28,
                top: 2,
            })
            .unwrap();
        let last = rows.last().unwrap();
        assert_eq!(last[9..11], b.advective_ns);
        assert_eq!(last[11..13], b.pressure_ns);
        assert_eq!(last[13..15], b.normal_ns);
        assert_eq!(last[15], b.top_advection_ns);
        assert_eq!(last[16], b.top_molecular_ns);
        assert_eq!(last[17], b.top_modeled_ns);
        assert_eq!(last[19], b.top_centered_ns);
        assert_eq!(last[20], b.top_volume_m3);
        let mut replayed = Tables {
            balance: Some(Vec::new()),
            ..Tables::default()
        };
        let mut schedule = tables.budgets.as_slice();
        c.march(
            &mut c.flow()?,
            &mut replayed,
            Some(Replay::new(&mut schedule)?),
        )?;
        assert_eq!(tables.balance, replayed.balance);

        c.options.balance = Balance::Off;
        let mut default = Tables::<Vec<u8>>::default();
        c.march(&mut c.flow()?, &mut default, None)?;
        tables.balance = None;
        assert_eq!(tables, default);
        Ok(())
    }
}
