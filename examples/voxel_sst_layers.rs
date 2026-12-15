//! Fully developed channel with wall-normal grading. SI units as in
//! voxel_sst_channel. Print the lower half only after checking symmetry.
#[path = "voxel_sst_layers/layered.rs"]
mod layered;
#[path = "voxel_sst_layers/open.rs"]
mod open;
#[path = "voxel_sst_layers/periodic.rs"]
mod periodic;
use rheon::voxel_material::{
    ChannelForcing, MaterialProperties, SstProduction,
    sst_column::{ColumnReport, SstColumn, SstLayer},
};
use std::{
    error::Error,
    io::{self, Write},
};
type Result<T> = std::result::Result<T, Box<dyn Error>>;
const NU: f64 = 1. / 182.088;
const BULK: f64 = 15.690975649174892;
const USAGE: &str = "voxel_sst_layers N GROWTH matched|gradient [K_FACTOR | --layered END_S | --periodic STEPS [cuda] | --open|--developed RECEIVER_N END_S [cuda]]";

fn profile(
    n: usize,
    growth: f64,
    mode: SstProduction,
    factor: f64,
) -> Result<(SstColumn, ColumnReport)> {
    if !(4..=2048).contains(&n)
        || !(0.0..=8.0).contains(&growth)
        || !factor.is_normal()
        || factor <= 0.
    {
        return Err(USAGE.into());
    }
    let pos = |i: usize| {
        let x = i as f64 / n as f64;
        if growth == 0. {
            x
        } else {
            (growth * x).exp_m1() / growth.exp_m1()
        }
    };
    let faces: Vec<_> = (0..=n)
        .map(pos)
        .chain((0..n).rev().map(|i| 2. - pos(i)))
        .collect();
    let fields: Vec<_> = faces
        .windows(2)
        .map(|a| {
            let z = 0.5 * (a[0] + a[1]);
            let y = z.min(2. - z);
            SstLayer {
                u: (0.41 * y / NU).ln_1p() / 0.41 + 5.,
                k: factor * 3. * (1. - (-y / (16. * NU)).exp()).powi(2),
                omega: 80. * NU / y.powi(2) + 1. / (0.123 * y),
            }
        })
        .collect();
    let mut s = SstColumn::new(
        &faces,
        &fields,
        MaterialProperties::new(1., NU)?,
        mode,
        16 << 20,
    )?;
    // Centreline differences on the finest uniform grid reach the
    // roundoff floor before the coarser grids' 1e-10 row tolerance.
    let tolerance = if n > 1024 { 1e-9 } else { 1e-10 };
    let report = s.equilibrate(ChannelForcing::BulkSpeed(BULK), tolerance, 6000, || false)?;
    for (a, b) in s.layers()[..n].iter().zip(s.layers().iter().rev()) {
        for (lo, hi) in [(a.u, b.u), (a.k, b.k), (a.omega, b.omega)] {
            if (lo - hi).abs() > 1e-8 * lo.abs().max(1.) {
                return Err("asymmetric channel solution".into());
            }
        }
    }
    Ok((s, report))
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let n = args.next().ok_or(USAGE)?.parse()?;
    let growth = args.next().ok_or(USAGE)?.parse()?;
    let production = args.next().ok_or(USAGE)?;
    let mode = match production.as_str() {
        "matched" => SstProduction::StrainWork,
        "gradient" => SstProduction::CellGradient,
        _ => return Err(USAGE.into()),
    };
    let option = args.next();
    if option.as_deref() == Some("--layered") {
        let end = args.next().ok_or(USAGE)?.parse()?;
        if args.next().is_some() || mode != SstProduction::StrainWork || n > 128 {
            return Err(USAGE.into());
        }
        let (s, _) = profile(n, growth, mode, 1.)?;
        let mut out = io::BufWriter::new(io::stdout().lock());
        layered::run(&s, end, &mut out)?;
        out.flush()?;
        return Ok(());
    }
    if matches!(
        option.as_deref(),
        Some("--periodic" | "--open" | "--developed")
    ) {
        let (s, _) = profile(n, growth, mode, 1.)?;
        let count = args.next().ok_or(USAGE)?.parse()?;
        let mut out = io::BufWriter::new(io::stdout().lock());
        let cuda = |args: &mut std::iter::Skip<std::env::Args>| -> Result<bool> {
            match args.next().as_deref() {
                None => Ok(false),
                Some("cuda") if args.next().is_none() => Ok(true),
                _ => Err(USAGE.into()),
            }
        };
        if option.as_deref() == Some("--periodic") {
            periodic::check(&s, count, cuda(&mut args)?, &mut out)?;
        } else {
            let end = args.next().ok_or(USAGE)?.parse()?;
            open::run(
                &s,
                count,
                end,
                option.as_deref() == Some("--developed"),
                cuda(&mut args)?,
                &mut out,
            )?;
        }
        out.flush()?;
        return Ok(());
    }
    let factor = option.map(|v| v.parse()).transpose()?.unwrap_or(1.);
    if args.next().is_some() {
        return Err(USAGE.into());
    }
    let (s, r) = profile(n, growth, mode, factor)?;
    let mut out = io::BufWriter::new(io::stdout().lock());
    writeln!(
        out,
        "i,lo,hi,u,k,omega,nu_t,shear,k_flux,omega_flux,drive,bulk,iterations,production"
    )?;
    for i in 0..n {
        let q = s.layers()[i];
        let f = s.fluxes().unwrap()[i];
        writeln!(
            out,
            "{i},{},{},{},{},{},{},{},{},{},{},{},{},{production}",
            s.faces()[i],
            s.faces()[i + 1],
            q.u,
            q.k,
            q.omega,
            s.eddy_viscosity().unwrap()[i],
            f.shear_pa,
            f.k_flux,
            f.omega_flux,
            r.acceleration_m_s2,
            r.bulk_m_s,
            r.iterations
        )?;
    }
    out.flush()?;
    eprintln!("{r:?}");
    Ok(())
}
