//! A periodic row of counter-rotating vortices at the X inlet.
//! The drive supplies interval-mean tangential traces for advection.
use super::{Case, PI, Result, TAU, Write, positive};
use rheon::voxel_material::layered::InletTangents;

pub(super) const HEADER: &str = "step,time,dt,amplitude_m_s,frequency_hz,sine,cosine";

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Vortex {
    amplitude: f64,
    frequency: f64,
}
impl Vortex {
    pub(super) fn new(amplitude: f64, frequency: f64) -> Result<Self> {
        if !positive(amplitude) || !(frequency == 0. || positive(frequency)) {
            return Err("expected a positive vortex speed and nonnegative frequency".into());
        }
        Ok(Self {
            amplitude,
            frequency,
        })
    }
    // Time averages of sin and cos of the travel phase. The time step
    // can change during a retry and has to be included in this integral.
    fn phase(self, t: f64, dt: f64) -> [f64; 2] {
        let half = PI * self.frequency * dt;
        let sinc = if half == 0. { 1. } else { half.sin() / half };
        let (s, c) = (TAU * self.frequency * (t + dt / 2.)).sin_cos();
        [s * sinc, c * sinc]
    }
}

pub(super) struct Drive {
    mode: Vortex,
    phase: [f64; 2],
    v: Vec<f64>,
    w: Vec<f64>,
}
impl Drive {
    pub(super) fn new(mode: Vortex, c: &Case) -> Self {
        let count = c.input.u.len() * c.nz;
        Self {
            mode,
            phase: [0.; 2],
            v: vec![0.; count + c.nz],
            w: vec![0.; count],
        }
    }
    pub(super) fn sample(&mut self, c: &Case, time: f64, dt: f64) -> InletTangents<'_> {
        let ny = c.input.u.len();
        let dz = c.span / c.nz as f64;
        self.phase = self.mode.phase(time, dt);
        let [sine, cosine] = self.phase;
        // psi = V Lz/(2 pi) sin^2(pi(y-1)) sin(2 pi z/Lz - 2 pi f t)
        // on 1 < y/H < 2. Sharing edge values gives discrete zero
        // divergence of the increment on every graded inlet panel.
        let phase = |k: usize| {
            let (s, c0) = (TAU * (k % c.nz) as f64 / c.nz as f64).sin_cos();
            self.mode.amplitude * c.span / TAU * (s * cosine - c0 * sine)
        };
        for k in 0..c.nz {
            let (left, right) = (phase(k), phase(k + 1));
            let mut prev = 0.;
            for (j, &y) in c.input.y.iter().enumerate() {
                let shape = if y > 1. && y < 2. {
                    (PI * (y - 1.)).sin().powi(2)
                } else {
                    0.
                };
                let psi = shape * left;
                self.v[k * (ny + 1) + j] = c.input.v[j] + (shape * right - psi) / dz;
                if j > 0 {
                    self.w[k * ny + j - 1] = (prev - psi) / c.input.width(j - 1);
                }
                prev = psi;
            }
        }
        InletTangents {
            v: &self.v,
            w: &self.w,
        }
    }
    pub(super) fn write(&self, step: u64, time: f64, dt: f64, out: &mut impl Write) -> Result<()> {
        writeln!(
            out,
            "{step},{time},{dt},{},{},{},{}",
            self.mode.amplitude, self.mode.frequency, self.phase[0], self.phase[1]
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Mode, Options, Tables,
        tests::{case, rows},
    };

    #[test]
    fn mode_requires_finite_parameters_and_resolved_inlet() -> Result<()> {
        let parse = |a: &str, f: &str| {
            Options::parse(
                ["--growth", "--inlet-vortex", a, f]
                    .map(String::from)
                    .into_iter(),
            )
        };
        for (a, f) in [("NaN", "0"), ("0", "1"), ("1", "-0.25"), ("1", "inf")] {
            assert!(parse(a, f).is_err());
        }
        let mut c = case(Mode::Donor, 0.)?;
        c.x_per_h = 2;
        c.options = parse("0.05", "0")?;
        c.flow()?;
        c.nz = 1;
        assert!(c.flow().is_err());
        c.nz = 4;
        c.input.y[3] = 2.;
        assert!(c.flow().is_err());
        Ok(())
    }

    #[test]
    fn increment_is_a_zero_mean_curl_on_graded_panels() -> Result<()> {
        let mut c = case(Mode::Limited, 0.)?;
        c.nz = 7;
        c.input.y[3] = 1.5;
        let q = &c.input;
        let ny = q.u.len();
        let dz = c.span / c.nz as f64;
        let mut drive = Drive::new(Vortex::new(0.05, 0.25)?, &c);
        let traces = drive.sample(&c, 0.2, 0.01);
        let v = |k: usize, j: usize| traces.v[k * (ny + 1) + j] - q.v[j];
        let w = |k: usize, j: usize| traces.w[(k % c.nz) * ny + j];
        assert!(v(0, 3) > 0.04 && w(0, 2) > 0.);
        for j in 0..ny {
            assert!((0..c.nz).map(|k| v(k, j)).sum::<f64>().abs() < 1e-15);
            assert!((0..c.nz).map(|k| w(k, j)).sum::<f64>().abs() < 1e-15);
            for k in 0..c.nz {
                let div = (v(k, j + 1) - v(k, j)) / q.width(j) + (w(k + 1, j) - w(k, j)) / dz;
                assert!(div.abs() < 1e-15);
                if j != 3 {
                    assert_eq!(v(k, j), 0.);
                }
                if j != 2 && j != 3 {
                    assert_eq!(w(k, j), 0.);
                }
                assert_eq!(v(k, ny), 0.);
            }
        }
        Ok(())
    }

    #[test]
    fn phase_preserves_impulse_under_subdivision() -> Result<()> {
        assert_eq!(Vortex::new(0.05, 0.)?.phase(7., 3.), [0., 1.]);
        let mode = Vortex::new(0.05, 0.25)?;
        let first = mode.phase(0., 0.625);
        let last = mode.phase(0.625, 0.375);
        for i in 0..2 {
            let impulse = first[i] * 0.625 + last[i] * 0.375;
            assert!((impulse - 2. / PI).abs() < 1e-15);
            assert!(mode.phase(0.25, 4.)[i].abs() < 1e-15);
        }
        Ok(())
    }

    #[test]
    fn retries_sample_and_record_only_accepted_intervals() -> Result<()> {
        let mut c = case(Mode::Limited, 0.)?;
        c.options.vortex = Some(Vortex::new(0.05, 0.25)?);
        let mut flow = c.flow()?;
        let mut tables = Tables::<Vec<u8>> {
            vortex: Some(vec![]),
            ..Tables::default()
        };
        c.march(&mut flow, &mut tables, None)?;
        let history = rows(&tables.budgets);
        let forcing = rows(tables.vortex.as_ref().unwrap());
        assert!(history[0][3] > 1.);
        assert_eq!(forcing.len(), history.len());
        let mut sum = [0.; 2];
        for (b, row) in history.iter().zip(forcing) {
            assert_eq!(&b[..3], &row[..3]);
            assert_eq!(&row[3..5], &[0.05, 0.25]);
            for i in 0..2 {
                sum[i] += row[2] * row[5 + i];
            }
            let angle = PI * row[1] / 2.;
            assert!((sum[0] - (1. - angle.cos()) * 2. / PI).abs() < 1e-14);
            assert!((sum[1] - angle.sin() * 2. / PI).abs() < 1e-14);
        }
        assert!(c.wake_rms(&flow)[3] > 1e-8);
        Ok(())
    }
}
