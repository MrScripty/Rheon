//! Driven 3D channel with wall-normal motion and a transverse pressure wave.
//! voxel_wall_wave cpu-mg|cuda-mg N STEPS donor|centered
#[path = "voxel_wall_wave/exact.rs"]
mod exact;
#[path = "support/forced_channel.rs"]
mod forced_channel;

use forced_channel::{MU, RHO, backend, channel};
use rheon::{
    Axis, GridGeometry,
    voxel_material::{MAX_VOXEL_AXIS_CELLS, MomentumTransport, VoxelMaterialState as State},
};
use std::{error::Error, f64::consts::TAU, fmt::Write};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const PERIOD: f64 = 0.032;
const LIMIT: usize = 2_usize.saturating_pow(32);
const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const HEADER: &str = concat!(
    "backend,n,steps,transport,rule,step,iterations,time_s,amplitude,speed_rms_m_s,speed_max_m_s,",
    "normal_max_m_s,pressure_rms_pa,pressure_max_pa,shear_rms_pa,shear_max_pa,wall_force_error_n,",
    "divergence_s_inv,bound_s_inv,before_j,viscous_j,dissipation_w,explicit_j,body_j,impulse_defect_ns\n"
);

fn point([nx, ny, _]: [usize; 3], i: usize) -> [usize; 3] {
    [i % nx, i / nx % ny, i / nx / ny]
}

#[derive(Default)]
struct Norm {
    squares: f64,
    peak: f64,
    count: usize,
}
impl Norm {
    fn add(&mut self, value: f64) {
        self.squares += value * value;
        self.peak = self.peak.max(value.abs());
        self.count += 1;
    }
    fn rms(&self) -> f64 {
        (self.squares / self.count as f64).sqrt()
    }
}

struct Solution {
    faces: [Vec<[f64; 4]>; 3],
    pressure: Vec<f64>,
}

impl Solution {
    fn new(grid: &GridGeometry) -> Self {
        let n = grid.counts();
        let faces = std::array::from_fn(|d| {
            let axis = AXES[d];
            let dims = grid.face_counts(axis);
            (0..grid.face_len(axis))
                .map(|i| {
                    let mut p = point(dims, i);
                    if d == 0 && (p[d] == 0 || p[d] == n[d]) {
                        return [0.; 4];
                    }
                    p[d] %= n[d];
                    exact::sample(d, grid.face_position(axis, p).unwrap(), grid.spacing()[0])
                })
                .collect()
        });
        let pressure = (0..grid.cell_len())
            .map(|i| exact::pressure(grid.cell_position(point(n, i)).unwrap()))
            .collect();
        Self { faces, pressure }
    }

    fn force(&self, input: &mut [Vec<f64>; 3], theta: f64, step: usize, dt: f64) {
        let start = (step - 1) as f64 * theta;
        let end = step as f64 * theta;
        let rate = (end.sin() - start.sin()) / dt;
        let mean = (start.cos() - end.cos()) / theta;
        let square = 0.5 - ((2. * end).sin() - (2. * start).sin()) / (4. * theta);
        for (out, field) in input.iter_mut().zip(&self.faces) {
            for (b, &[u, lap, adv, dp]) in out.iter_mut().zip(field) {
                *b = rate * u + square * adv + (dp - mean * MU * lap) / RHO;
            }
        }
    }

    fn errors(&self, state: &State, amp: f64, quadratic: bool) -> Result<Observation> {
        let grid = state.geometry();
        let n = grid.counts();
        let h = grid.spacing()[0];
        let mut obs = Observation::default();
        for (d, axis) in AXES.into_iter().enumerate() {
            let dims = grid.face_counts(axis);
            let u = state.velocity(axis);
            for (i, &v) in u.iter().enumerate() {
                let p = point(dims, i);
                if p[d] == n[d] || (d == 0 && p[d] == 0) {
                    continue;
                }
                let error = v - amp * self.faces[d][i][0];
                obs.speed.add(error);
                if d == 0 {
                    obs.normal = obs.normal.max(error.abs());
                    continue;
                }
                obs.momentum[d] += v;
                if p[0] == 0 || p[0] == n[0] - 1 {
                    let high = p[0] != 0;
                    let slope = if quadratic {
                        3.5 * v - 0.5 * u[if high { i - 1 } else { i + 1 }]
                    } else {
                        2. * v
                    };
                    let x = grid.face_position(axis, p).unwrap();
                    obs.shear
                        .add(MU * slope / h - amp * exact::shear(d, x, h, high));
                }
            }
            obs.momentum[d] *= RHO * grid.cell_volume();
        }
        let p = state.pressure().ok_or("missing pressure")?;
        let diff = || p.iter().zip(&self.pressure).map(|(a, b)| a - b);
        let mean = diff().sum::<f64>() / p.len() as f64;
        for e in diff() {
            obs.pressure.add(e - mean);
        }
        Ok(obs)
    }
}

#[derive(Default)]
struct Observation {
    speed: Norm,
    normal: f64,
    pressure: Norm,
    shear: Norm,
    momentum: [f64; 3],
}

fn run(name: &str, n: usize, steps: usize, transport: &str) -> Result<String> {
    let backend = backend(name)?;
    let method = match transport {
        "donor" => MomentumTransport::DonorCell,
        "centered" => MomentumTransport::Centered,
        _ => return Err("expected donor or centered".into()),
    };
    if !(16..=MAX_VOXEL_AXIS_CELLS).contains(&n)
        || !n.is_multiple_of(2)
        || !(4..=4096).contains(&steps)
    {
        return Err("expected even N from 16 to 256, 4 to 4096 steps".into());
    }
    let grid = GridGeometry::new(
        [n, n / 2, n / 2].map(|q| q as u64),
        [1. / n as f64; 3],
        [0.; 3],
    )?;
    let target = Solution::new(&grid);
    let mut input = AXES.map(|a| vec![0.; grid.face_len(a)]);
    let dt = PERIOD / steps as f64;
    let theta = TAU / steps as f64;
    let mut csv = String::from(HEADER);
    for (rule, quadratic) in [("half-cell", false), ("quadratic", true)] {
        let mut sim = channel(&grid, 0, backend, quadratic, method)?;
        let mut previous = [0.; 3];
        for i in 1..=steps {
            target.force(&mut input, theta, i, dt);
            let r = sim.step(dt, input.each_ref().map(Vec::as_slice), |_| false)?;
            let state = sim.state();
            let amp = (i as f64 * theta).sin();
            let obs = target.errors(state, amp, quadratic)?;
            let v = r.step.viscosity;
            let [low, high] = v.domain_wall_force_n[0];
            let mut loads = 0.;
            let mut defect = 0.;
            for (d, component) in [(1, 1.), (2, 0.5)] {
                // The sine term has zero mean on each 0.5 × 0.5 wall.
                let force =
                    0.25 * MU * 0.08 * component * 2. * 0.75 * ((i - 1) as f64 * theta).sin();
                loads += (low[d] + force).powi(2) + (high[d] - force).powi(2);
                // No pressure or transport impulse across periodic seams.
                let wall = dt * (low[d] + high[d]);
                defect += (obs.momentum[d] - previous[d] - r.impulse_ns[d] + wall).powi(2);
            }
            previous = obs.momentum;
            write!(
                csv,
                "{name},{n},{steps},{transport},{rule},{i},{}",
                r.step.projection.pressure.iterations
            )?;
            for x in [
                state.time(),
                amp,
                obs.speed.rms(),
                obs.speed.peak,
                obs.normal,
                obs.pressure.rms(),
                obs.pressure.peak,
                obs.shear.rms(),
                obs.shear.peak,
                loads.sqrt(),
                r.step.projection.actual_divergence_max,
                v.spectral_bound,
                v.kinetic_before,
                v.kinetic_after,
                v.dissipation,
                v.explicit_correction_j,
                r.work_j,
                defect.sqrt(),
            ] {
                if !x.is_finite() {
                    return Err("nonfinite channel comparison".into());
                }
                write!(csv, ",{x:.17e}")?;
            }
            csv.push('\n');
        }
    }
    Ok(csv)
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [name, n, steps, transport] = args.as_slice() else {
        return Err("expected cpu-mg|cuda-mg N STEPS donor|centered".into());
    };
    print!("{}", run(name, n.parse()?, steps.parse()?, transport)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_an_inconsistent_period_grid_or_method() {
        for (n, steps, method) in [(16, 3, "donor"), (17, 8, "centered"), (16, 8, "other")] {
            assert!(run("cpu-mg", n, steps, method).is_err());
        }
    }

    fn check_wave(backend: &str) {
        for method in ["donor", "centered"] {
            let csv = run(backend, 16, 8, method).unwrap();
            let mut lines = csv.lines();
            let fields: Vec<_> = lines.next().unwrap().split(',').collect();
            for rule in ["half-cell", "quadratic"] {
                for step in 1..=8 {
                    let row: Vec<_> = lines.next().unwrap().split(',').collect();
                    assert_eq!(row.len(), fields.len());
                    let field = |name| row[fields.iter().position(|&f| f == name).unwrap()];
                    let read = |name| field(name).parse::<f64>().unwrap();
                    assert_eq!(field("rule"), rule);
                    assert_eq!(field("transport"), method);
                    assert_eq!(read("step"), f64::from(step));
                    assert!(read("iterations") > 0.);
                    assert!(read("pressure_rms_pa") > 0.);
                    assert!(read("pressure_rms_pa") < 0.002);
                    assert!(read("normal_max_m_s") > 0.);
                    assert!(read("normal_max_m_s") < 0.001);
                    assert!(read("divergence_s_inv") < 1e-9);
                    assert!(read("impulse_defect_ns") < 1e-15);
                    // At step 3 the stress operator uses the preceding crest.
                    if step == 3 {
                        let limit = if rule == "quadratic" { 2e-6 } else { 1.5e-5 };
                        assert!(read("wall_force_error_n") < limit);
                    }
                }
            }
            assert_eq!(lines.next(), None);
        }
    }

    #[test]
    fn driven_wave_projects_and_balances_the_wall_impulse() {
        check_wave("cpu-mg");
    }

    #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
    #[test]
    #[ignore = "requires a CUDA device"]
    fn cuda_wave_projects_and_balances_the_wall_impulse() {
        check_wave("cuda-mg");
    }
}
