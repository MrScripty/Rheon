//! Decaying transverse wave advected through a periodic unit cube.
//! `span` and `matched` use cycle transport and cubic shear. They differ
//! in the mass used for pressure corrections at the slab boundary.
//! voxel_oblique_wave cpu-mg|cuda-mg N uniform|moment|zero-mean|damped|affine|cubic|combined|skew|cycle|span|matched [16|32]
use rheon::{
    Axis, GridGeometry, PressureSettings,
    voxel_material::{
        MaterialPair, MaterialProperties, MomentumTransport, PressureBackend, RefinedCutCells,
        VoxelMaterialConfig, VoxelMaterialPhysics, VoxelMaterialSimulation as Simulation,
        VoxelMaterialState as State, WallBlock,
    },
};
use std::{
    error::Error,
    f64::consts::{PI, TAU},
    io::Write,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const LIMIT: usize = 2 << 30;
const END: f64 = 1. / 128.;
const NU: f64 = 1. / 256.;
const U: [f64; 3] = [0.375, 0.125, 0.0625];
const B: [f64; 3] = [0.125, 0.0625, -0.0625];
const K: [f64; 3] = [2., -1., 3.];
const HEADER: &str = "backend,n,mode,steps,time_s,dt_s,rms_m_s,max_m_s,before_j,after_j,exact_after_j,drift_x_ns,drift_y_ns,drift_z_ns,transfer_x_ns,transfer_y_ns,transfer_z_ns,host_bytes,device_bytes";

// K.B = 0, so self-advection vanishes. Each tangential integral contributes
// a sinc. The normal finite difference supplies the third in the divergence,
// leaving the same common factor on all three terms of K.B.
fn field(h: f64, t: f64) -> impl Fn(Axis, [f64; 3]) -> f64 {
    let decay = (-NU * TAU.powi(2) * 14. * t).exp();
    let sinc = K.map(|k| {
        let a = PI * k * h;
        a.sin() / a
    });
    let amplitude = [0, 1, 2].map(|d| B[d] * decay * sinc[(d + 1) % 3] * sinc[(d + 2) % 3]);
    move |axis, x| {
        let d = match axis {
            Axis::X => 0,
            Axis::Y => 1,
            Axis::Z => 2,
        };
        let phase = [0, 1, 2].map(|i| K[i] * (x[i] - U[i] * t));
        U[d] + amplitude[d] * (TAU * phase.into_iter().sum::<f64>() + 0.37).sin()
    }
}

#[derive(Clone, Copy, Default)]
struct Sum {
    value: f64,
    carry: f64,
}

impl Sum {
    fn add(&mut self, x: f64) {
        let y = x - self.carry;
        let next = self.value + y;
        self.carry = (next - self.value) - y;
        self.value = next;
    }
}

#[derive(Default)]
struct Sample {
    mass: Sum,
    momentum: [Sum; 3],
    kinetic: Sum,
    exact: Sum,
    square: Sum,
    max: f64,
}

impl Sample {
    fn measure(outer: &State, inner: Option<(&State, WallBlock)>) -> Result<Self> {
        let mut s = Self::default();
        s.region(outer, inner.map(|(_, b)| b))?;
        if let Some((child, _)) = inner {
            s.region(child, None)?;
        }
        if s.mass.value != 1. {
            return Err("incomplete unit cube quadrature".into());
        }
        Ok(s)
    }

    // The refined slab spans Y and Z. Each physical cell at unit density
    // owns half the mass on both its faces, including seams and slab ends.
    fn region(&mut self, state: &State, slab: Option<WallBlock>) -> Result<()> {
        let grid = state.geometry();
        let [nx, ny, nz] = grid.counts();
        let field = field(grid.spacing()[0], state.time());
        let half = 0.5 * grid.cell_volume();
        for k in 0..nz {
            for j in 0..ny {
                for i in 0..nx {
                    if slab.is_some_and(|b| (b.lower()[0]..b.upper()[0]).contains(&i)) {
                        continue;
                    }
                    self.mass.add(grid.cell_volume());
                    for (d, a) in [Axis::X, Axis::Y, Axis::Z].into_iter().enumerate() {
                        for side in [0, 1] {
                            let mut p = [i, j, k];
                            p[d] += side;
                            let u =
                                state.velocity(a)[grid.face_index(a, p).ok_or("invalid face")?];
                            let reference =
                                field(a, grid.face_position(a, p).ok_or("invalid position")?);
                            let error = (u - reference).abs();
                            self.momentum[d].add(half * u);
                            self.kinetic.add(0.5 * half * u * u);
                            self.exact.add(0.5 * half * reference * reference);
                            self.square.add(half * error * error);
                            self.max = self.max.max(error);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn drift(&self) -> [f64; 3] {
        // The mass is exactly 1 kg. Analytic momentum is U in N·s.
        [0, 1, 2].map(|d| self.momentum[d].value - U[d])
    }
}

fn simulation(n: usize, backend: PressureBackend) -> Result<Simulation> {
    let h = 1. / n as f64;
    let grid = GridGeometry::new([n as u64; 3], [h; 3], [0.; 3])?;
    if backend.device_array_bytes(&grid)? > LIMIT {
        return Err("pressure device arrays exceed 2 GiB".into());
    }
    let fluid = MaterialProperties::new(1., NU)?;
    let mut sim = Simulation::new_with_pressure_backend(
        grid,
        MaterialPair::new(fluid, fluid),
        &vec![1.; n.pow(3)],
        VoxelMaterialConfig {
            gravity: [0.; 3],
            pressure: PressureSettings {
                relative_residual: 1e-10,
                absolute_residual: 1e-12,
                divergence_limit: 1e-8,
                max_iterations: 2000,
            },
            memory_limit: LIMIT,
        },
        VoxelMaterialPhysics {
            periodic_axes: [true; 3],
            momentum_transport: MomentumTransport::Centered,
            ..Default::default()
        },
        backend,
    )?;
    sim.initialize_periodic_velocity(field(h, 0.))?;
    Ok(sim)
}

fn check_clock(step: usize, expected: f64, dt: f64, state: &State) -> Result<()> {
    if dt != expected || state.time() != step as f64 * expected {
        return Err(format!(
            "unexpected clock on step {step}, dt={dt}, time={}",
            state.time()
        )
        .into());
    }
    Ok(())
}

fn run(label: &str, n: usize, mode: &str, steps: usize, mut out: impl Write) -> Result<()> {
    let backend = match label {
        "cpu-mg" => PressureBackend::Multigrid,
        "cuda-mg" => PressureBackend::CudaMultigrid,
        _ => return Err("expected cpu-mg or cuda-mg".into()),
    };
    if !n.is_power_of_two() || !(16..=128).contains(&n) {
        return Err("N must be 16, 32, 64 or 128".into());
    }
    if !matches!(steps, 16 | 32) {
        return Err("the wave requires 16 or 32 equal steps".into());
    }
    let dt = END / steps as f64;
    let mut transfer = [Sum::default(); 3];
    let (start, end, host, device) = match mode {
        "uniform" => {
            let mut sim = simulation(n, backend)?;
            let start = Sample::measure(sim.state(), None)?;
            for i in 1..=steps {
                let step = sim.step(dt, |_| false)?;
                check_clock(i, dt, step.dt, sim.state())?;
            }
            let end = Sample::measure(sim.state(), None)?;
            let device = backend.device_array_bytes(sim.state().geometry())?;
            (start, end, sim.allocated_bytes(), device)
        }
        "moment" | "zero-mean" | "damped" | "affine" | "cubic" | "combined" | "skew" | "cycle"
        | "span" | "matched" => {
            let mut flow = RefinedCutCells::new_periodic(
                simulation(n / 2, backend)?,
                [n / 8, 0, 0],
                [3 * n / 8, n / 2, n / 2],
                LIMIT,
                field(1. / n as f64, 0.),
            )?;
            flow.enable_two_way_with_pressure_passes(2, 2, 2);
            match mode {
                "moment" => flow.enable_moment_subface_pressure()?,
                "span" => flow.enable_full_span_subface_pressure()?,
                "matched" => flow.enable_matched_subface_pressure()?,
                _ => flow.enable_zero_mean_subface_pressure()?,
            }
            flow.enable_viscous_coupling()?;
            match mode {
                "affine" | "combined" => flow.enable_affine_interface_advection()?,
                "skew" => flow.enable_skew_interface_advection()?,
                "cycle" | "span" | "matched" => flow.enable_cycle_interface_advection()?,
                _ => {}
            }
            if matches!(
                mode,
                "cubic" | "combined" | "skew" | "cycle" | "span" | "matched"
            ) {
                flow.enable_cubic_interface_shear()?;
            }
            if mode == "damped" {
                flow.enable_subface_viscosity()?;
            }
            let sample =
                |f: &RefinedCutCells| Sample::measure(f.coarse(), Some((f.fine(), f.block())));
            let start = sample(&flow)?;
            let mut kinetic = start.kinetic.value;
            for i in 1..=steps {
                let (step, energy) = flow.step_with_periodic_energy(dt, |_| false)?;
                check_clock(i, dt, step.coarse.dt, flow.coarse())?;
                check_clock(i, dt, step.fine.dt, flow.fine())?;
                if !energy.before.kinetic_j.is_finite()
                    || !energy.after.kinetic_j.is_finite()
                    || (energy.before.kinetic_j - kinetic).abs() > 1e-12
                {
                    return Err("inconsistent initial composite energy".into());
                }
                kinetic = energy.after.kinetic_j;
                let moment = step
                    .subface_pressure
                    .and_then(|s| s.moment_transfer)
                    .ok_or("missing interface moment transfer")?;
                for (sum, impulse) in transfer.iter_mut().zip(moment.impulse_ns) {
                    sum.add(impulse);
                }
            }
            let end = sample(&flow)?;
            if (end.kinetic.value - kinetic).abs() > 1e-12 {
                return Err("inconsistent final composite energy".into());
            }
            (
                start,
                end,
                flow.allocated_bytes(),
                flow.device_array_bytes(),
            )
        }
        _ => {
            return Err(
                "expected uniform, moment, zero-mean, damped, affine, cubic, combined, skew, cycle, span or matched"
                    .into(),
            );
        }
    };
    if start.max > 1e-14 || start.drift().iter().any(|p| p.abs() > 1e-14) {
        return Err("initial velocity disagrees with the analytic wave".into());
    }
    let [px, py, pz] = end.drift();
    let [tx, ty, tz] = transfer.map(|s| s.value);
    let values = [
        steps as f64 * dt,
        dt,
        (end.square.value / end.mass.value).sqrt(),
        end.max,
        start.kinetic.value,
        end.kinetic.value,
        end.exact.value,
        px,
        py,
        pz,
        tx,
        ty,
        tz,
    ];
    if values.iter().any(|v| !v.is_finite()) {
        return Err("nonfinite wave measurement".into());
    }
    writeln!(out, "{HEADER}")?;
    write!(out, "{label},{n},{mode},{steps}")?;
    for v in values {
        write!(out, ",{v:.17e}")?;
    }
    writeln!(out, ",{host},{device}")?;
    out.flush()?;
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let steps = match args.as_slice() {
        [_, _, _] => 16,
        [_, _, _, steps] => steps.parse()?,
        _ => {
            return Err("usage: voxel_oblique_wave cpu-mg|cuda-mg N uniform|moment|zero-mean|damped|affine|cubic|combined|skew|cycle|span|matched [16|32]".into());
        }
    };
    run(
        &args[0],
        args[1].parse()?,
        &args[2],
        steps,
        std::io::stdout().lock(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_fluxes_match_on_both_slab_ends() {
        for n in [16, 32, 64, 128] {
            let h = 1. / n as f64;
            let parent = field(2. * h, 0.);
            let fine = field(h, 0.);
            for x in [0.25, 0.75] {
                for j in (1..n).step_by(2) {
                    for k in (1..n).step_by(2) {
                        let y = j as f64 * h;
                        let z = k as f64 * h;
                        let mut mean = 0.;
                        for dy in [-0.5 * h, 0.5 * h] {
                            for dz in [-0.5 * h, 0.5 * h] {
                                mean += 0.25 * fine(Axis::X, [x, y + dy, z + dz]);
                            }
                        }
                        assert!((parent(Axis::X, [x, y, z]) - mean).abs() < 2e-15);
                    }
                }
            }
        }
    }

    // On every complete Y row the sinusoid and its square have means
    // zero and one half. The two nested levels each own half the volume.
    fn energy(n: f64, t: f64) -> f64 {
        let power = |k: f64| {
            let a = PI * k / n;
            (a.sin() / a).powi(2)
        };
        let wave = 4. * power(1.) * power(3.) + power(2.) * (power(3.) + power(1.));
        41. / 512. + wave * (-28. * NU * TAU.powi(2) * t).exp() / 1024.
    }

    #[test]
    fn cpu_clock_and_sampled_energy_match_the_analytic_mode() -> Result<()> {
        assert!(run("cpu-mg", 16, "damped", 17, std::io::sink()).is_err());
        assert!(run("cpu-mg", 16, "cycles", 16, std::io::sink()).is_err());
        assert!(run("cpu-mg", 16, "matched", 17, std::io::sink()).is_err());
        assert!(run("cpu-mg", 16, "cycle", 17, std::io::sink()).is_err());
        for mode in [
            "uniform",
            "moment",
            "zero-mean",
            "damped",
            "affine",
            "cubic",
            "combined",
            "skew",
            "cycle",
            "span",
            "matched",
        ] {
            let steps = if mode == "damped" { 32 } else { 16 };
            let mut bytes = Vec::new();
            run("cpu-mg", 16, mode, steps, &mut bytes)?;
            let mut lines = std::str::from_utf8(&bytes)?.lines();
            assert_eq!(lines.next(), Some(HEADER));
            let row: Vec<_> = lines.next().unwrap().split(',').collect();
            assert_eq!(row.len(), HEADER.split(',').count());
            assert_eq!(row[2], mode);
            assert!(lines.next().is_none());
            assert_eq!(row[4].parse::<f64>()?, END);
            assert_eq!(row[5].parse::<f64>()?, END / steps as f64);
            let expected = |t| {
                if mode == "uniform" {
                    energy(16., t)
                } else {
                    0.5 * (energy(8., t) + energy(16., t))
                }
            };
            assert!((row[8].parse::<f64>()? - expected(0.)).abs() < 1e-14);
            assert!((row[10].parse::<f64>()? - expected(END)).abs() < 1e-14);
            let rms = row[6].parse::<f64>()?;
            assert!(rms > 0. && rms < 0.01);
            assert_eq!(row[18], "0");
        }
        Ok(())
    }
}
