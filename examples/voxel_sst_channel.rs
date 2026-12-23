//! Steady, fully developed SST-2003m benchmark for a planar half-channel.
//! Run voxel_sst_channel CELLS_PER_HALF_HEIGHT [INITIAL_K_FACTOR].
//! Or use voxel_sst_channel --check-3d CELLS_PER_HALF_HEIGHT STEPS [--cuda].
//! Unit half-height, unit density. Only the flow rate and viscosity are
//! prescribed. The wall shear, velocity, k and omega are solved together.
use rheon::voxel_material::sst::{SstPoint, SstTerms, evaluate, wall_omega};
use std::{
    env,
    error::Error,
    io::{self, Write},
};
#[path = "voxel_sst_channel/equilibrium.rs"]
mod equilibrium;

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const RE: f64 = 182.088;
const NU: f64 = 1. / RE;
const BULK: f64 = 15.690975649174892;
const MAX_ITERATIONS: usize = 4000;
const TOL: f64 = 1e-10;

struct Profile {
    u: Vec<f64>,
    k: Vec<f64>,
    omega: Vec<f64>,
    tau: f64,
    h: f64,
    wall_omega: f64,
}

impl Profile {
    fn new(n: usize, amplitude: f64) -> Result<Self> {
        if !(8..=1024).contains(&n) || !amplitude.is_normal() || amplitude <= 0. {
            return Err("Expected 8..1024 half-gap cells and a positive initial k factor".into());
        }
        let h = 1. / n as f64;
        let mut p = Self {
            u: Vec::with_capacity(n),
            k: Vec::with_capacity(n),
            omega: Vec::with_capacity(n),
            tau: 1.,
            h,
            wall_omega: wall_omega(NU, h / 2.)?,
        };
        // Smooth positive seeds. The nonlinear iteration has no DNS profile input.
        for i in 0..n {
            let y = (i as f64 + 0.5) * h;
            p.u.push((0.41 * y / NU).ln_1p() / 0.41 + 5.);
            p.k.push(amplitude * 3. * (1. - (-y / (16. * NU)).exp()).powi(2));
            p.omega.push(80. * NU / y.powi(2) + 1. / (0.123 * y));
        }
        Ok(p)
    }

    fn closure(&self) -> Result<Vec<SstTerms>> {
        (0..self.u.len())
            .map(|i| {
                let grad = |v: &[f64], wall| {
                    let left = if i == 0 {
                        2. * (v[i] - wall)
                    } else {
                        v[i] - v[i - 1]
                    };
                    let right = v.get(i + 1).map_or(0., |q| q - v[i]);
                    0.5 * (left + right) / self.h
                };
                Ok(evaluate(&SstPoint {
                    nu: NU,
                    density: 1.,
                    wall_distance: self.h * (i as f64 + 0.5),
                    k: self.k[i],
                    omega: self.omega[i],
                    velocity_gradient: [[0., grad(&self.u, 0.), 0.], [0.; 3], [0.; 3]],
                    grad_k: [0., grad(&self.k, 0.), 0.],
                    grad_omega: [0., grad(&self.omega, self.wall_omega), 0.],
                })?)
            })
            .collect()
    }
}

// Each face uses a shared coefficient. Only molecular diffusion reaches
// the wall, half a cell from the first sample. The centre has zero flux.
struct Diffusion {
    conductance: Vec<f64>,
    wall: f64,
    h: f64,
}

impl Diffusion {
    fn new(h: f64, wall: f64, diffusivity: &[f64]) -> Self {
        let mut conductance = Vec::with_capacity(diffusivity.len() + 1);
        conductance.push(2. * NU / h);
        conductance.extend(diffusivity.windows(2).map(|d| 0.5 * (d[0] + d[1]) / h));
        conductance.push(0.);
        Self {
            conductance,
            wall,
            h,
        }
    }

    // Integrate d(tau)/dy = -drive for a unit drive, then normalize
    // the linear solution to the specified bulk velocity.
    fn momentum(&self) -> (Vec<f64>, f64) {
        let n = self.conductance.len() - 1;
        let mut u = Vec::with_capacity(n);
        let mut value = 0.;
        for (j, &c) in self.conductance[..n].iter().enumerate() {
            value += (1. - j as f64 * self.h) / c;
            u.push(value);
        }
        let drive = BULK * n as f64 / u.iter().sum::<f64>();
        for v in &mut u {
            *v *= drive;
        }
        (u, drive)
    }

    // Integrated finite-volume rows, Thomas elimination. 'sink' is a
    // positive rate multiplying the new unknown. Nonnegative production
    // and an implicit sink preserve positivity without clipping.
    fn solve(&self, terms: impl Iterator<Item = (f64, f64)>) -> Result<Vec<f64>> {
        let n = self.conductance.len() - 1;
        let mut q = vec![0.; n];
        let mut upper = vec![0.; n];
        for (i, (source, sink)) in terms.enumerate() {
            let lo = self.conductance[i];
            let hi = self.conductance[i + 1];
            let mut pivot = lo + hi + self.h * sink;
            let mut rhs = self.h * source;
            if i == 0 {
                rhs += lo * self.wall;
            } else {
                pivot -= lo * upper[i - 1];
                rhs += lo * q[i - 1];
            }
            if !pivot.is_normal() || pivot <= 0. || !rhs.is_finite() || rhs < 0. {
                return Err("Invalid scalar equation".into());
            }
            upper[i] = hi / pivot;
            q[i] = rhs / pivot;
        }
        for i in (0..n - 1).rev() {
            q[i] += upper[i] * q[i + 1];
        }
        Ok(q)
    }

    fn residual(&self, q: &[f64], terms: impl Iterator<Item = (f64, f64)>) -> Result<f64> {
        let mut worst = 0_f64;
        let mut left = self.conductance[0] * (q[0] - self.wall);
        for (i, (source, magnitude)) in terms.enumerate() {
            let right = q
                .get(i + 1)
                .map_or(0., |v| self.conductance[i + 1] * (v - q[i]));
            let net = (right - left + self.h * source).abs();
            let scale = left.abs() + right.abs() + self.h * magnitude;
            if !net.is_finite() || !scale.is_finite() || (scale == 0. && net != 0.) {
                return Err("Invalid steady residual".into());
            }
            if scale > 0. {
                worst = worst.max(net / scale);
            }
            left = right;
        }
        Ok(worst)
    }
}

struct Solution {
    field: Profile,
    terms: Vec<SstTerms>,
    iterations: usize,
    residual: f64,
}

fn relax(old: &mut [f64], trial: Vec<f64>) -> Result<()> {
    for (v, t) in old.iter_mut().zip(trial) {
        if t <= 0. || !t.is_normal() {
            return Err("Nonpositive or nonfinite iterate".into());
        }
        *v += 0.45 * (t - *v);
    }
    Ok(())
}

// The independent steady comparison interpolates coefficients linearly.
// For the 3D fixed-point check use the MAC mixed strain's harmonic rule.
#[derive(Clone, Copy)]
enum MomentumFace {
    Arithmetic,
    Harmonic,
}

fn solve(n: usize, amplitude: f64, limit: usize, face: MomentumFace) -> Result<Solution> {
    let mut p = Profile::new(n, amplitude)?;
    let mut residual = f64::INFINITY;
    for iteration in 0..=limit {
        let terms = p.closure()?;
        let equation = |wall, diffusivity: fn(&SstTerms) -> f64| {
            let d: Vec<_> = terms.iter().map(diffusivity).collect();
            Diffusion::new(p.h, wall, &d)
        };
        let mut momentum = equation(0., |t| NU + t.nu_t);
        if let MomentumFace::Harmonic = face {
            for (c, pair) in momentum.conductance[1..n].iter_mut().zip(terms.windows(2)) {
                *c = 2. / (p.h * (1. / (NU + pair[0].nu_t) + 1. / (NU + pair[1].nu_t)));
            }
        }
        let k = equation(0., |t| t.k_diffusivity);
        let w = equation(p.wall_omega, |t| t.omega_diffusivity);
        let ru = momentum.residual(&p.u, std::iter::repeat_n((p.tau, p.tau), n))?;
        let rk = k.residual(
            &p.k,
            terms
                .iter()
                .map(|t| (t.k_source(), t.k_production + t.k_destruction)),
        )?;
        let rw = w.residual(
            &p.omega,
            terms.iter().map(|t| {
                (
                    t.omega_source(),
                    t.omega_production + t.omega_destruction + t.cross_diffusion.abs(),
                )
            }),
        )?;
        let rb = (p.u.iter().sum::<f64>() / n as f64 / BULK - 1.).abs();
        residual = ru.max(rk).max(rw).max(rb);
        if residual <= TOL {
            return Ok(Solution {
                field: p,
                terms,
                iterations: iteration,
                residual,
            });
        }
        if iteration == limit {
            break;
        }
        let (velocity, tau) = momentum.momentum();
        let energy = k.solve(
            terms
                .iter()
                .zip(&p.k)
                .map(|(t, k)| (t.k_production, t.k_destruction / k)),
        )?;
        let frequency = w.solve(terms.iter().zip(&p.omega).map(|(t, w)| {
            (
                t.omega_production + t.cross_diffusion.max(0.),
                (t.omega_destruction - t.cross_diffusion.min(0.)) / w,
            )
        }))?;
        relax(&mut p.u, velocity)?;
        p.tau += 0.45 * (tau - p.tau);
        relax(&mut p.k, energy)?;
        relax(&mut p.omega, frequency)?;
    }
    Err(format!("Channel did not converge after {limit} iterations, residual {residual:e}").into())
}

fn main() -> Result<()> {
    let mut args = env::args().skip(1);
    let first = args.next().ok_or("Expected cells per half-gap")?;
    if first == "--check-3d" {
        return equilibrium::run(args);
    }
    let n = first.parse()?;
    let amplitude = args.next().map_or(Ok(1.), |s| s.parse::<f64>())?;
    if args.next().is_some() {
        return Err("Unexpected argument".into());
    }
    let Solution {
        field: p,
        terms,
        iterations,
        residual,
    } = solve(n, amplitude, MAX_ITERATIONS, MomentumFace::Arithmetic)?;
    let mut out = io::BufWriter::new(io::stdout().lock());
    writeln!(
        out,
        "n,re_tau,bulk,amplitude,iterations,residual,wall_pa,j,y,u,k,omega,nu_t,f1,f2,k_production,k_destruction,omega_production,omega_destruction,cross_diffusion,k_diffusivity,omega_diffusivity"
    )?;
    for (j, t) in terms.into_iter().enumerate() {
        writeln!(
            out,
            "{n},{RE},{BULK},{amplitude},{iterations},{residual},{},{j},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
            p.tau,
            (j as f64 + 0.5) * p.h,
            p.u[j],
            p.k[j],
            p.omega[j],
            t.nu_t,
            t.f1,
            t.f2,
            t.k_production,
            t.k_destruction,
            t.omega_production,
            t.omega_destruction,
            t.cross_diffusion,
            t.k_diffusivity,
            t.omega_diffusivity
        )?;
    }
    Ok(out.flush()?)
}
