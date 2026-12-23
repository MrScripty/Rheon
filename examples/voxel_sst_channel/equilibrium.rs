//! Lift a steady solution to the full 3D channel and measure drift under
//! actual 3D steps. This exercises the wall and all interior stress rows.
use super::{BULK, MAX_ITERATIONS, MomentumFace, NU, Result, solve};
use rheon::{
    Axis, GridGeometry, PressureSettings,
    voxel_material::{
        ForcedCutSimulation, MaterialPair, MaterialProperties, MomentumTransport, NoSlipWalls,
        PressureBackend, VoxelMaterialConfig, VoxelMaterialPhysics, VoxelMaterialSimulation,
    },
};
use std::io::{self, Write};

const LIMIT: usize = 256 << 20;

pub(super) fn run(mut args: impl Iterator<Item = String>) -> Result<()> {
    let n = args.next().ok_or("Expected half-gap cells")?.parse()?;
    let steps = args.next().ok_or("Expected steps")?.parse()?;
    let cuda = match args.next().as_deref() {
        None => false,
        Some("--cuda") if args.next().is_none() => true,
        _ => return Err("Unexpected option".into()),
    };
    let mut csv = io::BufWriter::new(io::stdout().lock());
    check(n, steps, cuda, &mut csv)?;
    Ok(csv.flush()?)
}

fn check(n: usize, steps: usize, cuda: bool, out: &mut impl Write) -> Result<()> {
    if !(8..=128).contains(&n) || !(1..=10000).contains(&steps) {
        return Err("Expected 8..128 cells per half-gap and 1..10000 steps".into());
    }
    let solution = solve(n, 1., MAX_ITERATIONS, MomentumFace::Harmonic)?;
    let p = solution.field;
    let grid = GridGeometry::new([4, 2 * n as u64, 4], [1., p.h, 1.], [0.; 3])?;
    let fluid = MaterialProperties::new(1., NU)?;
    let sim = VoxelMaterialSimulation::new_with_pressure_backend(
        grid.clone(),
        MaterialPair::new(fluid, fluid),
        &vec![0.; grid.cell_len()],
        VoxelMaterialConfig {
            gravity: [0.; 3],
            pressure: PressureSettings {
                relative_residual: 1e-10,
                absolute_residual: 1e-12,
                divergence_limit: 1e-7,
                max_iterations: 2000,
            },
            memory_limit: LIMIT,
        },
        VoxelMaterialPhysics {
            periodic_axes: [true, false, true],
            no_slip_walls: NoSlipWalls([[false; 2], [true; 2], [false; 2]]),
            momentum_transport: MomentumTransport::Centered,
            ..Default::default()
        },
        if cuda {
            PressureBackend::CudaMultigrid
        } else {
            PressureBackend::Cpu
        },
    )?;
    let mut flow = ForcedCutSimulation::new_channel(sim)?;
    let reflect = |j: usize| j.min(2 * n - 1 - j);
    flow.initialize_channel_velocity(
        |a, [_, j, _]| if a == Axis::X { p.u[reflect(j)] } else { 0. },
    )?;
    let replicate = |q: &[f64]| {
        (0..grid.cell_len())
            .map(|i| q[reflect((i / 4) % (2 * n))])
            .collect::<Vec<_>>()
    };
    let k0 = replicate(&p.k);
    let w0 = replicate(&p.omega);
    flow.enable_channel_sst(&k0, &w0)?;
    if cuda {
        flow.enable_cuda_viscosity(LIMIT)?;
    } else {
        flow.enable_channel_modes()?;
    }
    let initial = [Axis::X, Axis::Y, Axis::Z].map(|a| flow.state().velocity(a).to_vec());
    writeln!(
        out,
        "n,cuda,step,time_s,dt_s,attempts,wall_ref_pa,wall_low_pa,wall_high_pa,drive_pa_m,velocity_max_abs,k_max_rel,omega_max_rel,k_defect,omega_defect,courant"
    )?;
    for step in 1..=steps {
        let r = flow.step_channel_at_bulk_speed(0.01, Axis::X, BULK, |_| false)?;
        let budget = flow
            .channel_sst_report()
            .ok_or("Missing accepted balances")?;
        let (k, w) = flow.channel_sst().ok_or("Missing accepted fields")?;
        let relative = |q: &[f64], reference: &[f64]| {
            q.iter()
                .zip(reference)
                .map(|(v, r)| (v / r - 1.).abs())
                .fold(0., f64::max)
        };
        let mut du = 0_f64;
        for (a, prior) in [Axis::X, Axis::Y, Axis::Z].into_iter().zip(&initial) {
            for (v, u) in flow.state().velocity(a).iter().zip(prior) {
                du = du.max((v - u).abs());
            }
        }
        let dk = relative(k, &k0);
        let dw = relative(w, &w0);
        let [low, high] = r.step.viscosity.domain_wall_force_n[1].map(|f| f[0] / 16.);
        let drive = r.impulse_ns[0] / (32. * r.step.dt);
        writeln!(
            out,
            "{n},{cuda},{step},{},{},{},{},{low},{high},{drive},{du},{dk},{dw},{},{},{}",
            flow.state().time(),
            r.step.dt,
            r.step.attempts,
            p.tau,
            budget.k.defect,
            budget.omega.defect,
            budget.courant
        )?;
        if [du, dk, dw, low - p.tau, high - p.tau, drive - p.tau]
            .iter()
            .any(|v| !v.is_finite() || v.abs() > 1e-7)
        {
            return Err(format!("3D steady profile changed at step {step}").into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Diffusion, TOL};

    #[test]
    fn uniform_molecular_momentum_is_discrete_poiseuille() {
        for n in [8, 16, 32, 64] {
            let h = 1. / n as f64;
            let eq = Diffusion::new(h, 0., &vec![NU; n]);
            let (u, a) = eq.momentum();
            for (i, v) in u.iter().enumerate() {
                let y = (i as f64 + 0.5) * h;
                let exact = a * (y * (2. - y) + 0.25 * h * h) / (2. * NU);
                assert!((v - exact).abs() < 1e-12);
            }
            assert!((u.iter().sum::<f64>() / n as f64 - BULK).abs() < 1e-12);
            let solved = eq.solve(std::iter::repeat_n((a, 0.), n)).unwrap();
            for (x, y) in u.iter().zip(solved) {
                assert!((x - y).abs() < 1e-10);
            }
        }
    }

    #[test]
    fn distinct_starts_agree_and_short_iterations_fail() {
        let f = |a, n| solve(32, a, n, MomentumFace::Arithmetic);
        for a in [0., f64::NAN, -1.] {
            assert!(f(a, 10).is_err());
        }
        assert!(f(1., 3).is_err());
        let a = f(0.1, MAX_ITERATIONS).unwrap();
        let b = f(10., MAX_ITERATIONS).unwrap();
        assert!(a.residual <= TOL && b.residual <= TOL);
        assert!((a.field.tau - b.field.tau).abs() < 1e-8);
        for (x, y) in a.field.k.iter().zip(b.field.k) {
            assert!((x - y).abs() < 1e-7);
        }
    }

    #[test]
    fn three_dimensional_steps_preserve_coupled_equilibrium() {
        check(16, 5, false, &mut io::sink()).unwrap();
    }

    #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
    #[test]
    #[ignore = "requires a CUDA device"]
    fn cuda_stress_preserves_the_same_equilibrium() {
        check(16, 5, true, &mut io::sink()).unwrap();
    }
}
