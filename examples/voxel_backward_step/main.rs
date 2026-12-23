//! First accepted step of a one-metre backward-facing step in a 4 × 2 × 1 m duct.
//! The zero-k control isolates the mean-flow operators. Rows contain spanwise
//! averages of MAC velocities (m/s) and pressure (Pa). Forces on the step (N)
//! are integrated over the whole span.
mod fixture;
use fixture::{NU, NZ, RHO};
use rheon::{
    Axis,
    voxel_material::{MomentumTransport, PressureBackend},
};
use std::{error::Error, io::Write};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const USAGE: &str = "voxel_backward_step 4|8|16|32 limited|centered|donor [mg|cuda]";
const HEADER: &str =
    "n,dt,rho,nu,pressure_x,pressure_y,shear_x,shear_y,i,j,u_left,u_right,v_bottom,v_top,p";
struct Case {
    n: usize,
    momentum: MomentumTransport,
    pressure_backend: PressureBackend,
}

impl Case {
    fn parse(mut args: impl Iterator<Item = String>) -> Result<Self> {
        let n = args.next().ok_or(USAGE)?.parse::<usize>()?;
        let momentum = match args.next().as_deref() {
            Some("limited") => MomentumTransport::LimitedLinear,
            Some("centered") => MomentumTransport::Centered,
            Some("donor") => MomentumTransport::DonorCell,
            _ => return Err(USAGE.into()),
        };
        let pressure_backend = match args.next().as_deref() {
            None => PressureBackend::Cpu,
            Some("mg") => PressureBackend::Multigrid,
            Some("cuda") => PressureBackend::CudaMultigrid,
            _ => return Err(USAGE.into()),
        };
        if !matches!(n, 4 | 8 | 16 | 32) || args.next().is_some() {
            return Err(USAGE.into());
        }
        Ok(Self {
            n,
            momentum,
            pressure_backend,
        })
    }

    fn csv(&self) -> Result<Vec<u8>> {
        let n = self.n;
        let mut flow = fixture::uniform(n, self.momentum, self.pressure_backend)?;
        let (step, audit) = flow.step_with_open_momentum(0.025 / n as f64, |_| false)?;
        let dt = step.dt;
        let load = step.solid_load.ok_or("missing step load")?;
        let p = load.pressure.force_n;
        let s = load.viscosity.force_n;
        for d in 0..3 {
            let closure = audit.closure_ns[d];
            let pressure_error = audit.solid_pressure_ns[d] - dt * p[d];
            let shear_error = audit.solid_viscosity_ns[d] - dt * s[d];
            if ![closure, pressure_error, shear_error]
                .into_iter()
                .all(f64::is_finite)
                || closure.abs() > 1e-10
                || pressure_error.abs() > 1e-13
                || shear_error.abs() > 1e-13
            {
                return Err(format!(
                    "axis {d} failed momentum checks in N s, closure {closure}, pressure error {pressure_error}, shear error {shear_error}"
                )
                .into());
            }
        }
        let report = flow.report().ok_or("missing SST report")?;
        if report.k.after != 0. || report.strain_production != 0. {
            return Err("zero-k control produced turbulent kinetic energy".into());
        }

        let state = flow.state();
        let grid = state.geometry();
        let pressure = state.pressure().ok_or("missing accepted pressure")?;
        let meta = format!("{n},{dt},{RHO},{NU},{},{},{},{}", p[0], p[1], s[0], s[1]);
        let mut csv = Vec::new();
        writeln!(csv, "{HEADER}")?;
        for i in 0..4 * n {
            let floor = if i < n { n } else { 0 };
            for j in floor..2 * n {
                let mut mean = [0.; 5];
                for z in 0..NZ {
                    let face = |axis, x, y| {
                        state.velocity(axis)[grid.face_index(axis, [x, y, z]).unwrap()]
                    };
                    let plane = [
                        face(Axis::X, i, j),
                        face(Axis::X, i + 1, j),
                        face(Axis::Y, i, j),
                        face(Axis::Y, i, j + 1),
                        pressure[grid.cell_index([i, j, z]).unwrap()],
                    ];
                    for (avg, value) in mean.iter_mut().zip(plane) {
                        *avg += value / NZ as f64;
                    }
                }
                if !mean.into_iter().all(f64::is_finite) {
                    return Err(format!("nonfinite field at ({i},{j})").into());
                }
                let [left, right, bottom, top, pressure] = mean;
                writeln!(
                    csv,
                    "{meta},{i},{j},{left},{right},{bottom},{top},{pressure}"
                )?;
            }
        }
        Ok(csv)
    }
}

fn main() -> Result<()> {
    let csv = Case::parse(std::env::args().skip(1))?.csv()?;
    let mut stdout = std::io::stdout().lock();
    stdout.write_all(&csv)?;
    stdout.flush()?;
    Ok(())
}

#[test]
fn wet_rows_include_the_prescribed_profile_and_impermeable_step_faces() -> Result<()> {
    let case = Case::parse(["4", "limited"].into_iter().map(String::from))?;
    let text = String::from_utf8(case.csv()?)?;
    let mut lines = text.lines();
    assert_eq!(lines.next(), Some(HEADER));
    let mut rows = lines.map(|line| line.split(',').collect::<Vec<_>>());
    for i in 0..16 {
        for j in 0..8 {
            if i < 4 && j < 4 {
                continue;
            }
            let row = rows.next().expect("missing wet cell");
            assert_eq!(row.len(), 15);
            assert_eq!((row[8].parse::<usize>()?, row[9].parse::<usize>()?), (i, j));
            if i == 0 {
                assert_eq!(
                    row[10].parse::<f64>()?,
                    [0.4375, 0.9375, 0.9375, 0.4375][j - 4]
                );
            }
            if i == 4 && j < 4 {
                assert_eq!(row[10].parse::<f64>()?, 0.);
            }
            if i < 4 && j == 4 {
                assert_eq!(row[12].parse::<f64>()?, 0.);
            }
        }
    }
    assert!(rows.next().is_none());
    Ok(())
}
