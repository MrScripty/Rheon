//! Oscillating shear between two no-slip walls in the material solver.
//! voxel_wall_channel cpu-mg|cuda-mg N STEPS [x|y|z]
//! The final argument selects the wall normal. Drive the next cyclic axis.
//! Compare the per-interval CSV with tools/stokes_channel.py.
#[path = "support/forced_channel.rs"]
mod forced_channel;
use forced_channel::{MU, RHO, backend, channel};
use rheon::{
    Axis, GridGeometry,
    voxel_material::{MAX_VOXEL_AXIS_CELLS, MomentumTransport, VoxelMaterialState},
};
use std::{error::Error, f64::consts::TAU, fmt::Write};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const LABELS: [&str; 3] = ["x", "y", "z"];
const PERIOD: f64 = 0.008;
const LIMIT: usize = 1 << 28;

const HEADER: &str = concat!(
    "backend,n,steps,axis,rule,step,iterations,time_s,amplitude,speed_rms_m_s,speed_max_m_s,",
    "normal_max_m_s,cross_max_m_s,low_pa,high_pa,low_exact_pa,high_exact_pa,bound_s_inv,",
    "divergence_s_inv,pressure_max_pa,before_j,viscous_j,after_j,dissipation_w,explicit_j,",
    "body_j,before_ns,after_ns,body_ns,impulse_defect_ns,work_defect_j,viscous_defect_j\n"
);

// Value and first three derivatives of a product of squared distances.
// The product rule works at the wall roots without dividing by zero.
fn derivatives(roots: &[f64], x: f64) -> [f64; 4] {
    let mut p = [1., 0., 0., 0.];
    for &r in roots.iter().chain(roots) {
        for i in (1..4).rev() {
            p[i] = (x - r) * p[i] + i as f64 * p[i - 1];
        }
        p[0] *= x - r;
    }
    p
}

// Six Gauss nodes integrate the degree-ten profile and its derivatives.
fn mean(lo: f64, hi: f64, sample: impl Fn(f64) -> [f64; 2]) -> [f64; 2] {
    let mut result = [0.; 2];
    for (x, w) in [
        (0.2386191860831969, 0.467913934572691),
        (0.6612093864662645, 0.3607615730481386),
        (0.932469514203152, 0.1713244923791704),
    ] {
        for t in [-x, x] {
            let values = sample((lo + hi + t * (hi - lo)) * 0.5);
            for i in 0..2 {
                result[i] += 0.5 * w * values[i];
            }
        }
    }
    result
}

struct Profile {
    // Slab means of speed and its second derivative at unit amplitude.
    slabs: Vec<[f64; 2]>,
    // Signed shear on the wall at unit amplitude in Pa.
    traction: [f64; 2],
}

impl Profile {
    fn new(n: usize) -> Self {
        // Keep the tangential location and aperture from the original
        // 128³ bracket study fixed in metres as wall resolution changes.
        let xy = [0., 0.21, 0.42, 0.79, 1.];
        let scale = 3e10 * derivatives(&xy, 118. / 128.)[0];
        let [z, dz] = mean(65. / 128., 66. / 128., |q| {
            let [value, derivative, ..] = derivatives(&[0., 0.28, 0.72, 1.], q);
            [value, derivative]
        });
        let profile = |x| {
            let p = derivatives(&xy, x);
            [0, 1, 2].map(|i| scale * (0.8 * p[i] * dz - p[i + 1] * z))
        };
        let h = 1. / n as f64;
        let slabs = (0..n)
            .map(|i| {
                mean(i as f64 * h, (i + 1) as f64 * h, |x| {
                    let [speed, _, laplacian] = profile(x);
                    [speed, laplacian]
                })
            })
            .collect();
        Self {
            slabs,
            traction: [MU * profile(0.)[1], -MU * profile(1.)[1]],
        }
    }
}

struct Observation {
    kinetic: f64,
    momentum: f64,
    rms: f64,
    peak: [f64; 3],
}

fn observe(
    state: &VoxelMaterialState,
    profile: &Profile,
    normal: usize,
    amplitude: f64,
) -> Result<Observation> {
    let grid = state.geometry();
    let tangent = (normal + 1) % 3;
    let mass = RHO * grid.cell_volume();
    let mut result = Observation {
        kinetic: 0.,
        momentum: 0.,
        rms: 0.,
        peak: [0.; 3],
    };
    for (d, axis) in AXES.into_iter().enumerate() {
        let [nx, ny, _] = grid.face_counts(axis);
        let velocities = state.velocity(axis);
        for (f, &u) in velocities.iter().enumerate() {
            let mut p = [f % nx, (f / nx) % ny, f / (nx * ny)];
            if !u.is_finite() {
                return Err("nonfinite face speed".into());
            }
            if d != normal && p[d] == grid.counts()[d] {
                // Include only the lower copy in energy and momentum.
                p[d] = 0;
                if u != velocities[grid.face_index(axis, p).unwrap()] {
                    return Err("periodic seam velocities disagree".into());
                }
                continue;
            }
            if d == normal && (p[d] == 0 || p[d] == grid.counts()[d]) && u != 0. {
                return Err("nonzero normal speed at the channel wall".into());
            }
            result.kinetic += 0.5 * mass * u * u;
            let error = if d == tangent {
                result.momentum += mass * u;
                let e = u - amplitude * profile.slabs[p[normal]][0];
                result.rms += e * e;
                e
            } else {
                u
            };
            result.peak[d] = result.peak[d].max(error.abs());
        }
    }
    result.rms = (result.rms / grid.cell_len() as f64).sqrt();
    Ok(result)
}

fn run(name: &str, n: usize, steps: usize, axis: &str) -> Result<String> {
    let backend = backend(name)?;
    if !(4..=MAX_VOXEL_AXIS_CELLS).contains(&n) || steps < 4 {
        return Err("expected 4 to 256 wall-normal cells and at least four steps".into());
    }
    let d = LABELS
        .iter()
        .position(|&x| x == axis)
        .ok_or("expected x, y or z")?;
    let t = (d + 1) % 3;
    let mut counts = [n, 5, 4];
    counts.rotate_right(d);
    let h = 1. / n as f64;
    let area = (counts[t] * counts[(d + 2) % 3]) as f64 * h * h;
    let grid = GridGeometry::new(counts.map(|q| q as u64), [h; 3], [0.; 3])?;
    let [nx, ny, _] = grid.face_counts(AXES[t]);
    let mut input = AXES.map(|a| vec![0.; grid.face_len(a)]);
    let profile = Profile::new(n);
    let theta = TAU / steps as f64;
    let dt = PERIOD / steps as f64;
    let mut csv = String::from(HEADER);
    for (rule, quadratic) in [("half-cell", false), ("quadratic", true)] {
        let mut sim = channel(&grid, d, backend, quadratic, MomentumTransport::DonorCell)?;
        let mut previous = observe(sim.state(), &profile, d, 0.)?;
        for step in 1..=steps {
            let start = (step - 1) as f64 * theta;
            let end = step as f64 * theta;
            let amplitude = end.sin();
            let mean = (start.cos() - end.cos()) / theta;
            let rate = (amplitude - start.sin()) / dt;
            // Force both copies of each periodic seam identically.
            for (f, source) in input[t].iter_mut().enumerate() {
                let i = [f % nx, (f / nx) % ny, f / (nx * ny)][d];
                let [speed, laplacian] = profile.slabs[i];
                *source = rate * speed - MU / RHO * mean * laplacian;
            }
            let r = sim.step(dt, input.each_ref().map(Vec::as_slice), |_| false)?;
            let state = sim.state();
            if r.step.generation != step as u64 || r.step.dt != dt || r.step.time != state.time() {
                return Err("channel interval mismatch".into());
            }
            let now = observe(state, &profile, d, amplitude)?;
            let v = r.step.viscosity;
            let p = state.pressure().ok_or("missing channel pressure")?;
            if p.iter().any(|x| !x.is_finite()) {
                return Err("nonfinite channel pressure".into());
            }
            let peak_pressure = p.iter().map(|x| x.abs()).fold(0., f64::max);
            // The explicit shear is sampled at the start of the interval.
            let [low, high] = v.domain_wall_force_n[d].map(|force| force[t] / area);
            let [low_exact, high_exact] = profile.traction.map(|s| s * start.sin());
            let impulse =
                now.momentum - previous.momentum - r.impulse_ns[t] + dt * area * (low + high);
            let loss = dt * v.dissipation - v.explicit_correction_j;
            let work = now.kinetic - previous.kinetic + loss - r.work_j;
            let viscous = v.kinetic_after - v.kinetic_before + loss;
            write!(
                csv,
                "{name},{n},{steps},{axis},{rule},{step},{}",
                r.step.projection.pressure.iterations
            )?;
            for value in [
                state.time(),
                amplitude,
                now.rms,
                now.peak[t],
                now.peak[d],
                now.peak[(d + 2) % 3],
                low,
                high,
                low_exact,
                high_exact,
                v.spectral_bound,
                r.step.projection.actual_divergence_max,
                peak_pressure,
                v.kinetic_before,
                v.kinetic_after,
                now.kinetic,
                v.dissipation,
                v.explicit_correction_j,
                r.work_j,
                previous.momentum,
                now.momentum,
                r.impulse_ns[t],
                impulse.abs(),
                work.abs(),
                viscous.abs(),
            ] {
                if !value.is_finite() {
                    return Err("nonfinite channel observation".into());
                }
                write!(csv, ",{value:.17e}")?;
            }
            csv.push('\n');
            previous = now;
        }
    }
    Ok(csv)
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [backend, n, steps, rest @ ..] = args.as_slice() else {
        return Err("expected cpu-mg|cuda-mg N STEPS [x|y|z]".into());
    };
    if rest.len() > 1 {
        return Err("unexpected channel argument".into());
    }
    let out = run(
        backend,
        n.parse()?,
        steps.parse()?,
        rest.first().map_or("x", String::as_str),
    )?;
    print!("{out}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(value: f64, expected: f64) {
        let tolerance = 2e-12 * expected.abs() + 1e-16;
        assert!(
            (value - expected).abs() < tolerance,
            "{value} vs {expected}"
        );
    }

    #[test]
    fn gauss_means_match_rational_integrals_at_both_walls() {
        // Independent exact polynomial integration in tools/stokes_wall.py.
        for (n, first, last) in [
            (
                32,
                [-0.00414117238046542, 16.601870535510603],
                [0.00806622468626156, -31.282896615268033],
            ),
            (
                128,
                [-0.0016453984924107744, 24.005854996216055],
                [0.0031548847321961997, -44.34838506260273],
            ),
        ] {
            let p = Profile::new(n);
            for i in 0..2 {
                near(p.slabs[0][i], first[i]);
                near(p.slabs[n - 1][i], last[i]);
            }
            near(p.traction[0], -0.002 * 0.4876491587200468);
            near(p.traction[1], 0.002 * 0.9299613208243976);
        }
    }

    fn compare_to_slab(backend: &str, axis: &str) {
        let csv = run(backend, 32, 16, axis).unwrap();
        let mut lines = csv.lines();
        let fields: Vec<_> = lines.next().unwrap().split(',').collect();
        // Peak errors over a full reversal from tools/stokes_wall.py run(32, 16, ...).
        for (rule, speed, shear) in [
            ("half-cell", 3.905997151953944e-5, 8.293821144396611e-4),
            ("quadratic", 2.037212157207733e-5, 3.25112282187457e-4),
        ] {
            let mut peak_speed = 0_f64;
            let mut peak_shear = 0_f64;
            for step in 1..=16 {
                let row: Vec<_> = lines.next().unwrap().split(',').collect();
                assert_eq!(row.len(), fields.len());
                let field = |key| row[fields.iter().position(|&c| c == key).unwrap()];
                let read = |key| field(key).parse::<f64>().unwrap();
                assert_eq!(field("backend"), backend);
                assert_eq!(field("axis"), axis);
                assert_eq!(field("rule"), rule);
                assert_eq!(read("step"), step as f64);
                near(read("time_s"), step as f64 * 0.0005);
                if step == 5 || step == 13 {
                    let sign = if step == 5 { 1. } else { -1. };
                    assert!(sign * read("low_pa") < 0.);
                    assert!(sign * read("high_pa") > 0.);
                }
                for name in [
                    "normal_max_m_s",
                    "cross_max_m_s",
                    "divergence_s_inv",
                    "pressure_max_pa",
                ] {
                    assert_eq!(read(name), 0.);
                }
                for name in ["impulse_defect_ns", "work_defect_j", "viscous_defect_j"] {
                    assert!(read(name).abs() < 1e-17);
                }
                peak_speed = peak_speed.max(read("speed_max_m_s"));
                peak_shear = peak_shear.max((read("high_pa") - read("high_exact_pa")).abs());
            }
            near(peak_speed, speed);
            near(peak_shear, shear);
        }
        assert_eq!(lines.next(), None);
    }

    #[test]
    fn periodic_material_channel_matches_reversing_slab_in_each_orientation() {
        for axis in LABELS {
            compare_to_slab("cpu-mg", axis);
        }
    }

    #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
    #[test]
    #[ignore = "requires a CUDA device"]
    fn cuda_material_channel_matches_reversing_slab_in_each_orientation() {
        for axis in LABELS {
            compare_to_slab("cuda-mg", axis);
        }
    }

    #[test]
    fn unstable_channel_intervals_are_never_shortened() {
        use rheon::voxel_material::VoxelMaterialError;
        let err = run("cpu-mg", 256, 4, "x").unwrap_err();
        let Some(VoxelMaterialError::ViscousStability { number }) = err.downcast_ref() else {
            panic!("expected a viscous stability rejection, got {err}");
        };
        near(*number, 0.002 * 24. * 0.001 * 256_f64.powi(2));
    }
}
