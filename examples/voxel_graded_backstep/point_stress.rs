//! Instantaneous predictions on the two cell centres straddling a station.
//! The velocity gradient, k and eddy viscosity all use the same accepted state.
use super::{Case, Flow, GROWTH, Result, Write};
use rheon::voxel_material::sst::{self, ReynoldsLaw, reynolds_stress};

pub(super) const HEADER: &str = "step,time,x,i,j,y,plane,k,omega,nu_t,ux,uy,uz,vx,vy,vz,wx,wy,wz,linear_n,linear_s,linear_scale,linear_production,qcr_n,qcr_s,qcr_scale,qcr_production";

#[cfg_attr(test, derive(Default, Debug, PartialEq))]
pub(super) struct Tables<W> {
    pub points: W,
    pub balance: W,
}

pub(super) const FORCES: &str = "step,time,cells,limited_cells,min_scale,free_x_n,free_y_n,free_z_n,fixed_x_n,fixed_y_n,fixed_z_n,wall_x_n,wall_y_n,wall_z_n,force_l1_n,free_work_w,fixed_work_w,relief_w,power_l1_w";

pub(super) fn forces(flow: &mut Flow, step: u64, time: f64, out: &mut impl Write) -> Result<()> {
    let r = flow.quadratic_balance(|| false)?;
    write!(
        out,
        "{step},{time},{},{},{}",
        r.cells, r.limited_cells, r.min_scale
    )?;
    for force in [r.free_force_n, r.fixed_force_n, r.wall_force_n] {
        for v in force {
            write!(out, ",{v}")?;
        }
    }
    writeln!(
        out,
        ",{},{},{},{},{}",
        r.force_l1_n, r.free_work_w, r.fixed_work_w, r.relief_w, r.power_l1_w
    )?;
    out.flush()?;
    Ok(())
}

impl Case {
    pub(super) fn point_stresses(
        &self,
        flow: &Flow,
        step: u64,
        time: f64,
        out: &mut impl Write,
    ) -> Result<()> {
        for x in GROWTH {
            let face = self.section(x);
            let floor = if x == 0. { self.input.height } else { 0 };
            for j in floor..self.input.u.len() {
                let y = 0.5 * (self.input.y[j] + self.input.y[j + 1]);
                for plane in 0..self.nz {
                    for i in [face - 1, face] {
                        let p = flow.sst_point([i, j, plane])?;
                        let nu_t = sst::evaluate(&p)?.nu_t;
                        write!(
                            out,
                            "{step},{time},{x},{i},{j},{y},{plane},{},{},{nu_t}",
                            p.k, p.omega
                        )?;
                        for v in p.velocity_gradient.iter().flatten() {
                            write!(out, ",{v}")?;
                        }
                        for law in [ReynoldsLaw::Linear, ReynoldsLaw::Qcr2000] {
                            let stress = reynolds_stress(law, p.velocity_gradient, p.k, nu_t)?;
                            let r = stress.covariance;
                            let n = (r[0][0] - r[1][1]) * 0.5;
                            write!(
                                out,
                                ",{n},{},{},{}",
                                -r[0][1], stress.scale, stress.production
                            )?;
                        }
                        writeln!(out)?;
                    }
                }
            }
        }
        out.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Balance, GrowthTables, Mode, Options, ScalarTransport, StationTables, Tables,
        tests::{case, rows},
    };

    #[test]
    fn stresses_require_growth_and_matching_output() -> Result<()> {
        let parse = |args: &[&str]| Options::parse(args.iter().map(|arg| arg.to_string()));
        assert!(!parse(&["--growth"])?.stresses);
        let settings = parse(&[
            "limited",
            "--limited-scalars-x",
            "--balance",
            "--stations",
            "--growth",
            "--stresses",
            "--inlet-mode",
            "0.02",
            "--clock",
            "steps.csv",
        ])?;
        assert!(settings.growth && settings.stresses);
        assert_eq!(settings.balance, Balance::Stations);
        assert_eq!(settings.scalars, ScalarTransport::LimitedX);
        assert_eq!(settings.inlet_amplitude, 0.02);
        assert_eq!(settings.clock, Some("steps.csv".into()));
        for args in [
            &["--stresses"][..],
            &["--stresses", "--growth"],
            &["--growth", "--stresses", "--stresses"],
            &["--growth", "--clock", "--stresses"],
            &["--growth", "--inlet-mode", "0.02", "--stresses"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
        let mut c = case(Mode::Donor, 0.)?;
        c.x_per_h = 2;
        c.nz = 1;
        c.options = parse(&["--growth", "--stresses"])?;
        for enabled in [true, false] {
            c.options.stresses = enabled;
            let mut f = c.flow()?;
            let mut tables = Tables::<Vec<u8>> {
                growth: Some(GrowthTables {
                    stresses: (!enabled).then(super::Tables::default),
                    ..GrowthTables::default()
                }),
                ..Tables::default()
            };
            assert!(c.march(&mut f, &mut tables, None).is_err());
            assert!(f.report().is_none() && tables.budgets.is_empty());
        }
        Ok(())
    }

    fn verify_stress(row: &[f64], point: sst::SstPoint) -> Result<()> {
        let g = point.velocity_gradient;
        let nu = sst::evaluate(&point)?.nu_t;
        assert_eq!(row.len(), 27);
        assert_eq!(row[7..10], [point.k, point.omega, nu]);
        assert_eq!(&row[10..19], g.as_flattened());

        // Independently expand the rotation correction using
        // [G-Gᵀ, G+Gᵀ] = 2(G Gᵀ - Gᵀ G). The isotropic part cancels
        // from both exported components and rotation does no work.
        let norm = g.iter().flatten().map(|v| v * v).sum::<f64>().sqrt();
        let correction = |i: usize, j: usize| {
            if norm == 0. {
                return 0.;
            }
            let difference: f64 = (0..3).map(|a| g[i][a] * g[j][a] - g[a][i] * g[a][j]).sum();
            0.6 * nu * difference / norm
        };
        let trace = g[0][0] + g[1][1] + g[2][2];
        let work = nu
            * ((0..3)
                .map(|i| 2. * (g[i][i] - trace / 3.).powi(2))
                .sum::<f64>()
                + (g[0][1] + g[1][0]).powi(2)
                + (g[0][2] + g[2][0]).powi(2)
                + (g[1][2] + g[2][1]).powi(2));
        for (offset, law) in [(19, ReynoldsLaw::Linear), (23, ReynoldsLaw::Qcr2000)] {
            let scale = reynolds_stress(law, g, point.k, nu)?.scale;
            assert_eq!(row[offset + 2], scale);
            let mut n = nu * (g[1][1] - g[0][0]);
            let mut s = nu * (g[0][1] + g[1][0]);
            if law == ReynoldsLaw::Qcr2000 {
                n += (correction(0, 0) - correction(1, 1)) / 2.;
                s -= correction(0, 1);
            }
            for (column, expected) in [(0, n), (1, s), (3, work)] {
                let value = row[offset + column];
                let target = scale * expected;
                assert!(
                    (value - target).abs() < 1e-13 * (point.k + target.abs()),
                    "{law:?} column {column}: {value} vs {target}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn rows_bracket_every_wet_station_in_the_accepted_flow_without_changing_tables() -> Result<()> {
        for (mode, nz, seed) in [(Mode::Donor, 1, 0.), (Mode::Limited, 4, 0.02)] {
            let mut c = case(mode, seed)?;
            c.x_per_h = 2;
            c.nz = nz;
            c.samples = 1;
            c.options.balance = Balance::Stations;
            c.options.growth = true;
            let tables = |enabled: bool| Tables::<Vec<u8>> {
                balance: Some(vec![]),
                stations: Some(StationTables::default()),
                growth: Some(GrowthTables {
                    stresses: enabled.then(super::Tables::default),
                    span: (nz > 1).then(Vec::new),
                    ..GrowthTables::default()
                }),
                ..Tables::default()
            };
            let mut original = c.flow()?;
            let mut baseline = tables(false);
            c.march(&mut original, &mut baseline, None)?;
            c.options.stresses = true;
            let mut sampled = c.flow()?;
            let mut outputs = tables(true);
            c.march(&mut sampled, &mut outputs, None)?;
            let super::Tables {
                points: csv,
                balance,
            } = outputs.growth.as_mut().unwrap().stresses.take().unwrap();
            let force = rows(&balance);
            assert_eq!(force.len(), 1);
            let r = &force[0];
            assert_eq!(r.len(), 19);
            assert_eq!(&r[..2], &[rows(&baseline.budgets).last().unwrap()[0], 1.]);
            assert_eq!(r[2], ((c.nx() * 5 - 8 * 2) * nz) as f64);
            assert!(r[14] > 0.);
            for d in 0..3 {
                assert!((r[5 + d] + r[8 + d] + r[11 + d]).abs() < 1e-12 * r[14]);
            }
            assert!((r[15] + r[16] - r[17]).abs() <= 1e-11 * r[18]);
            assert_eq!(outputs, baseline);
            assert_eq!(sampled.report(), original.report());
            assert_eq!(
                std::str::from_utf8(&csv)?.lines().next().unwrap(),
                concat!(
                    "step,time,x,i,j,y,plane,k,omega,nu_t,ux,uy,uz,vx,vy,vz,wx,wy,wz,",
                    "linear_n,linear_s,linear_scale,linear_production,qcr_n,qcr_s,qcr_scale,qcr_production"
                )
            );
            let step = rows(&baseline.budgets).last().unwrap()[0];
            let data = rows(&csv);
            assert!(data.iter().any(|r| (r[19] - r[23]).abs() > 1e-10));
            if nz > 1 {
                assert!(data.iter().any(|r| r[12].abs() > 1e-10));
            }
            let mut records = data.iter();
            for x in [0., 1., 1.5, 2., 2.5, 3., 4., 5., 5.5, 6.] {
                let face = ((4. + x) * 2.) as usize;
                for (j, bounds) in original.y_faces().windows(2).enumerate() {
                    if x == 0. && bounds[0] < 1. {
                        continue;
                    }
                    let y = (bounds[0] + bounds[1]) / 2.;
                    for plane in 0..nz {
                        for i in [face - 1, face] {
                            let row = records.next().unwrap();
                            assert_eq!(
                                row[..7],
                                [step, 1., x, i as f64, j as f64, y, plane as f64]
                            );
                            verify_stress(row, original.sst_point([i, j, plane])?)?;
                        }
                    }
                }
            }
            assert!(records.next().is_none());
        }
        Ok(())
    }
}
