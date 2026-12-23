//! Stream the X momentum change and signed impulses on the lower wake.
//! The centered alternative and the upward volume do not enter the sum.
use super::{Balance, Case, Flow, GROWTH, Result, Write, check};
use rheon::voxel_material::layered::XRegion;

pub(super) const HEADER: &str = "step,time,dt,x0,x1,j,y,before_ns,after_ns,left_advective_ns,right_advective_ns,left_pressure_ns,right_pressure_ns,left_normal_ns,right_normal_ns,top_advection_ns,top_molecular_ns,top_modeled_ns,wall_ns,top_centered_ns,top_volume_m3,residual_ns";
pub(super) const REGIONS: [(f64, f64); 2] = [(4., 6.), (6., 10.)];
pub(super) const SECTIONS: [(f64, f64); 3] = [(4., 5.), (5., 5.5), (5.5, 6.)];

impl Case {
    // Use the same station coordinates as profiles.csv. The mesh origin
    // is 4 H upstream of the lip. Each top is an actual layer boundary.
    pub(super) fn regions(
        &self,
        intervals: &[(f64, f64)],
    ) -> impl Iterator<Item = (f64, f64, XRegion)> {
        intervals.iter().copied().flat_map(|(x0, x1)| {
            let start = self.section(x0);
            let end = self.section(x1);
            (1..=self.input.height).map(move |top| (x0, x1, XRegion { start, end, top }))
        })
    }

    pub(super) fn growth_regions(&self) -> impl Iterator<Item = (f64, f64, XRegion)> {
        let y = &self.input.y;
        // The validated inlet has at least three interior faces. Strict
        // comparisons retain the lower index at a midpoint.
        let tops = [0.4, 0.5, 1., 1.5].map(|target| {
            (2..y.len() - 1).fold(1, |best, j| {
                if (y[j] - target).abs() < (y[best] - target).abs() {
                    j
                } else {
                    best
                }
            })
        });
        let sections = GROWTH[1..].windows(2).map(|pair| (pair[0], pair[1]));
        sections
            .chain([(GROWTH[1], GROWTH[GROWTH.len() - 1])])
            .flat_map(move |(x0, x1)| {
                let start = self.section(x0);
                let end = self.section(x1);
                // Increasing targets give nondecreasing nearest-face indices.
                tops.into_iter().enumerate().filter_map(move |(k, top)| {
                    (k == 0 || tops[k - 1] != top).then_some((x0, x1, XRegion { start, end, top }))
                })
            })
    }

    pub(super) fn enable_balance(&self, flow: &mut Flow) -> Result<()> {
        let mut regions = Vec::new();
        if self.options.balance != Balance::Off {
            regions.extend(self.regions(&REGIONS).map(|(_, _, region)| region));
        }
        if self.options.balance == Balance::Stations {
            regions.extend(self.regions(&SECTIONS).map(|(_, _, region)| region));
        }
        if self.options.growth_regions {
            // Station diagnostics already cover some of these same volumes.
            for (_, _, region) in self.growth_regions() {
                if !regions.contains(&region) {
                    regions.push(region);
                }
            }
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
        regions: impl Iterator<Item = (f64, f64, XRegion)>,
        out: &mut impl Write,
    ) -> Result<()> {
        for (x0, x1, region) in regions {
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
        GrowthTables, Mode, Options, Replay, StationTables, Tables,
        tests::{case, rows},
    };

    #[test]
    fn region_selection_requires_growth_and_uses_unique_nearest_faces() -> Result<()> {
        let parse = |s: &str| Options::parse(s.split_whitespace().map(str::to_owned));
        assert!(parse("--growth --regions")?.growth_regions);
        assert!(parse("--growth --stresses --regions --qcr2000")?.growth_regions);
        for bad in [
            "--regions",
            "--growth --regions --regions",
            "--growth --regions --stresses",
            "--growth --qcr2000 --regions",
            "--clock --regions",
        ] {
            assert!(parse(bad).is_err());
        }
        let mut c = case(Mode::Donor, 0.)?;
        c.options = parse("--growth --regions")?;
        assert!(c.flow().is_err());
        c.x_per_h = 2;
        // Ties at 0.5 and 1.5 go to the smaller face index, and 0.4
        // snaps to the same face as 0.5.
        c.input.y = vec![0., 0.25, 0.75, 1., 1.25, 1.75, 9.];
        let tops: Vec<_> = c.growth_regions().take(3).map(|(_, _, r)| r.top).collect();
        assert_eq!(tops, [1, 3, 4]);
        assert_eq!(c.growth_regions().count(), 27);
        Ok(())
    }

    #[test]
    fn growth_impulses_recover_the_union_and_replay_without_disturbing_other_tables() -> Result<()>
    {
        let mut c = case(Mode::Limited, 0.02)?;
        c.x_per_h = 2;
        c.options.growth = true;
        c.options.coupled = true;
        c.options.balance = Balance::Stations;
        let tables = |regions: bool| Tables {
            balance: Some(Vec::new()),
            coupled: Some(Vec::new()),
            stations: Some(StationTables::default()),
            growth: Some(GrowthTables {
                span: Some(Vec::new()),
                regions: regions.then(Vec::new),
                ..GrowthTables::default()
            }),
            ..Tables::default()
        };
        let mut baseline = tables(false);
        c.march(&mut c.flow()?, &mut baseline, None)?;
        c.options.growth_regions = true;
        let mut flow = c.flow()?;
        assert!(c.march(&mut flow, &mut tables(false), None).is_err());
        assert!(flow.report().is_none());
        let mut trial = tables(true);
        c.march(&mut flow, &mut trial, None)?;
        let mut replay = tables(true);
        let mut clock = trial.budgets.as_slice();
        c.march(&mut c.flow()?, &mut replay, Some(Replay::new(&mut clock)?))?;
        // Replay accepts the recorded intervals without adaptive retries.
        assert!(replay.growth == trial.growth && replay.coupled == trial.coupled);
        let csv = trial.growth.as_mut().unwrap().regions.take().unwrap();
        assert!(baseline == trial);
        assert_eq!(std::str::from_utf8(&csv)?.lines().next(), Some(HEADER));
        let history = rows(&trial.budgets);
        assert!(history[0][3] > 1.);
        let records = rows(&csv);
        let ends = [1., 1.5, 2., 2.5, 3., 4., 5., 5.5, 6.];
        let heights = [0.15, 1., 1.1];
        assert_eq!(records.len(), history.len() * 27);
        for (step, block) in history.iter().zip(records.chunks_exact(27)) {
            for (index, row) in block.iter().enumerate() {
                let (x, j) = (index / 3, index % 3);
                let span = if x == 8 {
                    [1., 6.]
                } else {
                    [ends[x], ends[x + 1]]
                };
                assert_eq!(row[..3], step[..3]);
                assert_eq!(row[3..5], span);
                assert_eq!(row[5..7], [(j + 1) as f64, heights[j]]);
                check("storage", row[8] - row[7], row[9..19].iter().sum())?;
            }
            for j in 0..3 {
                let whole = &block[24 + j];
                for col in [7, 8, 15, 16, 17, 18, 19, 20] {
                    check(
                        "sum over eight sections",
                        (0..8).map(|p| block[3 * p + j][col]).sum(),
                        whole[col],
                    )?;
                }
                for col in [9, 11, 13] {
                    assert_eq!(block[j][col], whole[col]);
                    assert_eq!(block[21 + j][col + 1], whole[col + 1]);
                    for p in 0..7 {
                        assert_eq!(block[3 * p + j][col + 1], -block[3 * p + j + 3][col]);
                    }
                }
            }
        }
        Ok(())
    }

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
