//! Persistent inlet variation and resolved velocities at measured sections.
use super::{Axis, Case, Flow, GROWTH, Result, TAU, Write};

impl Case {
    pub(super) fn inlet_factor(&self, k: usize) -> f64 {
        1. + self.options.inlet_amplitude * (TAU * k as f64 / self.nz as f64).cos()
    }

    pub(super) fn inlet_mode(&self, mut out: impl Write) -> Result<()> {
        writeln!(out, "amplitude,k,factor")?;
        for k in 0..self.nz {
            writeln!(
                out,
                "{},{k},{}",
                self.options.inlet_amplitude,
                self.inlet_factor(k)
            )?;
        }
        out.flush()?;
        Ok(())
    }

    // Sample both components at the same point in each plane before
    // multiplying or averaging. This preserves resolved correlations.
    pub(super) fn span_profiles(
        &self,
        flow: &Flow,
        step: u64,
        time: f64,
        out: &mut impl Write,
    ) -> Result<()> {
        let (nx, ny) = (self.nx(), self.input.u.len());
        let (u, v) = (flow.velocity(Axis::X), flow.velocity(Axis::Y));
        for x in GROWTH {
            let i = self.section(x);
            let floor = if x == 0. { self.input.height } else { 0 };
            for j in floor..ny {
                let y = (self.input.y[j] + self.input.y[j + 1]) * 0.5;
                for k in 0..self.nz {
                    let a = i + (nx + 1) * (j + ny * k);
                    let b = i + nx * (j + (ny + 1) * k);
                    let ux = (u[a - 1] + 2. * u[a] + u[a + 1]) * 0.25;
                    let vy = (v[b - 1] + v[b - 1 + nx] + v[b] + v[b + nx]) * 0.25;
                    writeln!(out, "{step},{time},{x},{j},{y},{k},{ux},{vy}")?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Balance, GROWTH_FLAG, GrowthTables, INLET_MODE, INTERMEDIATE, Mode, Options, StationTables,
        Tables, check,
        tests::{case, rows},
    };

    #[test]
    fn growth_and_inlet_require_resolvable_modes() -> Result<()> {
        let parse = |args: &[&str]| Options::parse(args.iter().map(|a| a.to_string()));
        let mut c = case(Mode::Limited, 0.)?;
        c.options = parse(&[
            "limited",
            GROWTH_FLAG,
            INLET_MODE,
            "0.02",
            "--clock",
            "input.csv",
        ])?;
        assert!(c.options.growth);
        assert_eq!(c.options.inlet_amplitude, 0.02);
        assert!(c.flow().err().unwrap().to_string().contains("even X_PER_H"));
        c.x_per_h = 2;
        c.nz = 1;
        assert!(
            c.flow()
                .err()
                .unwrap()
                .to_string()
                .contains("multiple spanwise")
        );
        for invalid in ["", "0", "-0.05", "NaN", "inf", "1", "1.1", "1e-311"] {
            assert!(parse(&[INLET_MODE, invalid]).is_err());
        }
        for args in [
            &[INLET_MODE][..],
            &[GROWTH_FLAG, GROWTH_FLAG],
            &["--clock", GROWTH_FLAG],
            &["--clock", INLET_MODE],
            &[INLET_MODE, "0.01", GROWTH_FLAG],
        ] {
            assert!(parse(args).is_err());
        }
        Ok(())
    }

    #[test]
    fn span_mode_preserves_inflow_and_initial_seed_and_persists() -> Result<()> {
        let mut c = case(Mode::Limited, 0.02)?;
        c.nz = 7;
        c.x_per_h = 2;
        let plain = c.flow()?.inlet_flux(1.)?;
        c.options.inlet_amplitude = 0.05;
        let mut flow = c.flow()?;
        let mut table = vec![];
        c.inlet_mode(&mut table)?;
        let data = rows(&table);
        let nx = c.nx();
        let ny = c.input.u.len();
        for iter in 0..=3 {
            if iter > 0 {
                flow.advance(0.025, 1e-7, || false)?;
            }
            let stats = flow.inlet_flux(1.)?;
            check("rate", stats.volume_m3_s, plain.volume_m3_s)?;
            check(
                "momentum",
                stats.momentum_x_n,
                plain.momentum_x_n * (1. + 0.05 * 0.05 / 2.),
            )?;
            for (k, r) in data.iter().enumerate() {
                assert_eq!(
                    r.as_slice(),
                    [0.05, k as f64, 1. + 0.05 * (TAU * k as f64 / 7.).cos()]
                );
                for j in c.input.height..ny {
                    let row = (j + k * ny) * (nx + 1);
                    let u = flow.velocity(Axis::X);
                    assert_eq!(u[row], c.input.u[j] * r[2]);
                    if iter == 0 {
                        assert_eq!(u[row + nx], u[row]);
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn growth_samples_only_fluid_and_preserves_existing_tables() -> Result<()> {
        for nz in [1, 4] {
            let mut c = case(Mode::Limited, 0.)?;
            c.x_per_h = 2;
            c.nz = nz;
            c.samples = 1;
            c.options.balance = Balance::Stations;
            let legacy = || Tables::<Vec<u8>> {
                balance: Some(vec![]),
                stations: Some(StationTables::default()),
                ..Tables::default()
            };
            let mut baseline = legacy();
            c.march(&mut c.flow()?, &mut baseline, None)?;
            c.options.growth = true;
            let mut tables = Tables {
                growth: Some(GrowthTables {
                    span: (nz > 1).then(Vec::new),
                    ..GrowthTables::default()
                }),
                ..legacy()
            };
            let mut f = c.flow()?;
            c.march(&mut f, &mut tables, None)?;
            let g = tables.growth.take().unwrap();
            assert_eq!(tables, baseline);
            let ny = c.input.u.len();
            let points = rows(&g.profiles);
            let edges = rows(&g.shear);
            assert_eq!(points.len(), GROWTH.len() * ny - c.input.height);
            assert_eq!(edges.len(), points.len() - GROWTH.len());
            assert_eq!(points[0][2..4], [0., c.input.height as f64]);
            assert_eq!(edges[0][2..4], [0., (c.input.height + 1) as f64]);
            let stations = baseline.stations.unwrap();
            let shared = |r: &&Vec<f64>| INTERMEDIATE.contains(&r[2]);
            assert_eq!(
                points.iter().filter(shared).cloned().collect::<Vec<_>>(),
                rows(&stations.profiles)
            );
            assert_eq!(
                edges.iter().filter(shared).cloned().collect::<Vec<_>>(),
                rows(&stations.shear)
            );
            if let Some(span) = g.span {
                let planes = rows(&span);
                assert_eq!(planes.len(), points.len() * nz);
                for (p, group) in points.iter().zip(planes.chunks_exact(nz)) {
                    for (k, r) in group.iter().enumerate() {
                        assert_eq!(p[..5], r[..5]);
                        assert_eq!(r[5], k as f64);
                    }
                    for col in [5, 6] {
                        check(
                            "span mean",
                            group.iter().map(|r| r[col + 1]).sum::<f64>() / nz as f64,
                            p[col],
                        )?;
                    }
                }
            }
        }
        Ok(())
    }
}
