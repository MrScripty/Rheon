//! Laminar controls for the graded 3D step. With uniform or graded spacing,
//! stdout is the first accepted wet-cell snapshot, in SI. Paired runs compare
//! both 3D solvers at identical times on the same uniform grid for 25 ms.
//! Capacity compares a (4n)³ graded mesh to its four-plane counterpart.
#[path = "voxel_backward_step/fixture.rs"]
mod fixture;
use fixture::{NU, NZ, RESERVOIR, RHO};
use rheon::{
    Axis,
    voxel_material::{
        MaterialProperties, MomentumTransport, PressureBackend,
        layered::{Duct, LayeredSstSimulation as Flow, Ledge, Profile},
    },
};
use std::{
    error::Error,
    io::{self, Write},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const USAGE: &str = "voxel_graded_step 4|8|16|32 uniform|graded|paired|capacity [DT_DIVISOR]";
const LIMIT: usize = 1 << 30;

fn flow(n: usize, graded: bool, limit: usize) -> Result<Flow> {
    mesh(n, n, NZ, graded, limit)
}

fn mesh(n: usize, height: usize, nz: usize, graded: bool, limit: usize) -> Result<Flow> {
    let y: Vec<_> = (0..=2 * height)
        .map(|j| {
            let r = j as f64 / height as f64 - 1.;
            1. + if graded {
                r * (0.25 + 0.75 * r.abs())
            } else {
                r
            }
        })
        .collect();
    let u: Vec<_> = y
        .windows(2)
        .map(|pair| {
            let q = (0.5 * (pair[0] + pair[1]) - 1.).max(0.);
            4. * q * (1. - q)
        })
        .collect();
    Ok(Flow::new_with_backward_step(
        Duct {
            nx: 4 * n,
            nz,
            dx: 1. / n as f64,
            dz: 1. / nz as f64,
            y: &y,
            fluid: MaterialProperties::new(RHO, RHO * NU)?,
            free_lid: false,
            developed: false,
            backflow: RESERVOIR,
        },
        Profile {
            u: &u.repeat(nz),
            v: &vec![0.; (2 * height + 1) * nz],
            w: &vec![0.; 2 * height * nz],
            scalars: &vec![RESERVOIR; 2 * height * nz],
            pressure_drop_per_m: 0.,
        },
        Ledge { lip: n, height },
        limit,
    )?)
}

fn snapshot(out: &mut impl Write, n: usize, dt: f64, graded: bool) -> Result<()> {
    let mut flow = flow(n, graded, LIMIT)?;
    let report = flow.advance(dt, 1e-8, || false)?;
    let load = report.step_load.ok_or("missing step load")?;
    if report.turbulence.k.after != 0. || report.turbulence.strain_production != 0. {
        return Err("nonzero turbulent kinetic energy in laminar control".into());
    }
    let [px, py, _] = load.pressure_trace_n;
    let sx = load.ledge_shear_n[0];
    let sy = load.riser_shear_n[1];
    let (nx, ny) = (4 * n, 2 * n);
    writeln!(
        out,
        "n,dt,rho,nu,pressure_x,pressure_y,shear_x,shear_y,i,j,u_left,u_right,v_bottom,v_top,p"
    )?;
    for i in 0..nx {
        for j in (if i < n { n } else { 0 })..ny {
            let mut mean = [0.; 5];
            for k in 0..NZ {
                let u = i + (nx + 1) * (j + ny * k);
                let v = i + nx * (j + (ny + 1) * k);
                let x = flow.velocity(Axis::X);
                let y = flow.velocity(Axis::Y);
                let p = flow.pressure()[i + nx * (j + ny * k)];
                for (s, val) in mean.iter_mut().zip([x[u], x[u + 1], y[v], y[v + nx], p]) {
                    *s += val / NZ as f64;
                }
            }
            let [l, r, b, t, p] = mean;
            writeln!(
                out,
                "{n},{dt},{RHO},{NU},{px},{py},{sx},{sy},{i},{j},{l},{r},{b},{t},{p}"
            )?;
        }
    }
    eprintln!(
        "bytes={} div_max={} reaction_n={:?}",
        flow.allocated_bytes(),
        report.max_divergence_per_s,
        load.pressure_reaction_n
    );
    Ok(())
}

fn difference(a: &[f64], b: &[f64]) -> Result<f64> {
    if a.len() != b.len() {
        return Err("mismatched fields".into());
    }
    let mut peak = 0_f64;
    for (&x, &y) in a.iter().zip(b) {
        if !(x - y).is_finite() {
            return Err("nonfinite comparison".into());
        }
        peak = peak.max((x - y).abs());
    }
    Ok(peak)
}

fn paired(out: &mut impl Write, n: usize, dt: f64, count: usize) -> Result<()> {
    let mut graded = flow(n, false, LIMIT)?;
    let mut uniform = fixture::uniform(n, MomentumTransport::DonorCell, PressureBackend::Cpu)?;
    writeln!(
        out,
        "n,time,dt,velocity_max_m_s,pressure_max_pa,pressure_force_max_n,shear_force_max_n"
    )?;
    for step in 1..=count {
        let a = graded.advance(dt, 1e-8, || false)?;
        let (b, _) = uniform.step_with_open_momentum(dt, |_| false)?;
        if b.dt != dt
            || a.turbulence.k.after != 0.
            || uniform.report().ok_or("missing SST report")?.k.after != 0.
        {
            return Err("a paired run changed its time step or generated k".into());
        }
        let state = uniform.state();
        let mut velocity = 0_f64;
        for axis in [Axis::X, Axis::Y, Axis::Z] {
            velocity = velocity.max(difference(graded.velocity(axis), state.velocity(axis))?);
        }
        let pressure = difference(
            graded.pressure(),
            state.pressure().ok_or("missing pressure")?,
        )?;
        let x = a.step_load.ok_or("missing graded step load")?;
        let y = b.solid_load.ok_or("missing uniform step load")?;
        let force = difference(&x.pressure_trace_n, &y.pressure.force_n)?;
        let shear = difference(
            &[x.ledge_shear_n[0], x.riser_shear_n[1]],
            &y.viscosity.force_n[..2],
        )?;
        writeln!(
            out,
            "{n},{},{dt},{velocity},{pressure},{force},{shear}",
            step as f64 * dt
        )?;
    }
    Ok(())
}

// The extrusion is deliberately invariant in Z. Include both the first
// factorization and two subsequent advances, but exclude comparison time.
fn capacity(out: &mut impl Write, n: usize, dt: f64) -> Result<()> {
    use std::time::Instant;
    let side = 4 * n;
    let mut control = mesh(n, 2 * n, NZ, true, LIMIT)?;
    let mut cube = mesh(n, 2 * n, side, true, 2 * LIMIT)?;
    writeln!(
        out,
        "side,step,dt,bytes,seconds,div_max,velocity_difference,pressure_difference,shear_x,pressure_x"
    )?;
    for step in 1..=3 {
        control.advance(dt, 1e-8, || false)?;
        let start = Instant::now();
        let r = cube.advance(dt, 1e-8, || false)?;
        let seconds = start.elapsed().as_secs_f64();
        let load = r.step_load.ok_or("missing load")?;
        let mut velocity = 0_f64;
        for (axis, plane) in [
            (Axis::X, side * (side + 1)),
            (Axis::Y, side * (side + 1)),
            (Axis::Z, side * side),
        ] {
            for row in cube.velocity(axis).chunks_exact(plane) {
                velocity = velocity.max(difference(row, &control.velocity(axis)[..plane])?);
            }
        }
        let mut pressure = 0_f64;
        for row in cube.pressure().chunks_exact(side * side) {
            pressure = pressure.max(difference(row, &control.pressure()[..side * side])?);
        }
        if pressure > 1e-8 || velocity > 1e-10 || r.turbulence.k.after != 0. {
            return Err("span-invariant control failed".into());
        }
        writeln!(
            out,
            "{side},{step},{dt},{},{seconds},{},{velocity},{pressure},{},{}",
            cube.allocated_bytes(),
            r.max_divergence_per_s,
            load.ledge_shear_n[0],
            load.pressure_trace_n[0]
        )?;
    }
    Ok(())
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let n = args.next().ok_or(USAGE)?.parse::<usize>()?;
    let mode = args.next().ok_or(USAGE)?;
    let by = args.next().as_deref().unwrap_or("1").parse::<usize>()?;
    if args.next().is_some() || !matches!(n, 4 | 8 | 16 | 32) || !(1..=128).contains(&by) {
        return Err(USAGE.into());
    }
    let dt = 0.025 / (n * by) as f64;
    let mut out = io::BufWriter::new(io::stdout().lock());
    match mode.as_str() {
        "capacity" => capacity(&mut out, n, dt)?,
        "paired" => paired(&mut out, n, dt, n * by)?,
        "uniform" | "graded" => snapshot(&mut out, n, dt, mode == "graded")?,
        _ => return Err(USAGE.into()),
    }
    Ok(out.flush()?)
}

#[test]
fn graded_first_step_moves_towards_initial_continuum_shear() -> Result<()> {
    let mut error = f64::INFINITY;
    for n in [4, 8, 16] {
        let mut csv = Vec::new();
        snapshot(&mut csv, n, 0.025 / n as f64, true)?;
        let text = String::from_utf8(csv)?;
        assert_eq!(text.lines().count(), 7 * n * n + 1);
        let shear = text
            .lines()
            .nth(1)
            .unwrap()
            .split(',')
            .nth(6)
            .unwrap()
            .parse::<f64>()?;
        assert!((shear - 4. * NU).abs() < error);
        error = (shear - 4. * NU).abs();
    }
    Ok(())
}

#[test]
fn budget_includes_the_step_pressure_factors() -> Result<()> {
    let needed = flow(4, true, LIMIT)?.allocated_bytes();
    assert_eq!(flow(4, true, needed)?.allocated_bytes(), needed);
    assert!(flow(4, true, needed - 1).is_err());
    Ok(())
}
