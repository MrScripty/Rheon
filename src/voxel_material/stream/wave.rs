//! Regular waves of any height below breaking over a flat bottom.
//!
//! An observer who moves with the waves sees a steady flow without
//! vorticity. A Fourier series for its stream function fulfils the equations
//! inside of the water and at the bottom. Newton's method finds the
//! coefficients for which the surface is a streamline of constant pressure,
//! as in <https://doi.org/10.1017/S0022112081002851>.
use super::{Error, Stream};
use crate::Axis;
use std::f64::consts::{PI, TAU};

/// Terms of the series.
const TERMS: usize = 16;
const UNKNOWNS: usize = 2 * TERMS + 5;
// Positions of the unknowns behind the surface heights and coefficients.
const SPEED: usize = 2 * TERMS + 1;
const NUMBER: usize = SPEED + 1;
const FLUX: usize = SPEED + 2;
const HEAD: usize = SPEED + 3;

/// Regular waves on water of constant depth that run along an axis. They have
/// their crest at the origin of that axis at time zero.
#[derive(Debug, Clone, PartialEq)]
pub struct RegularWave {
    along: usize,
    sign: f64,
    up: usize,
    upwards: f64,
    level: f64,
    depth: f64,
    current: f64,
    /// Wave number in 1/m and angular frequency in 1/s.
    number: f64,
    omega: f64,
    surface: [f64; TERMS + 1],
    speeds: [f64; TERMS],
}

/// Size, place and direction of a [RegularWave].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WaveSettings {
    /// From trough to crest in m.
    pub height_m: f64,
    /// Time between two crests at a fixed point in s.
    pub period_s: f64,
    /// Depth of the water at rest in m.
    pub depth_m: f64,
    /// Position of the surface at rest along the axis of gravity in m.
    pub level_m: f64,
    /// In m/s². Must follow one axis.
    pub gravity_m_s2: [f64; 3],
    /// Horizontal axis, and whether the waves run towards its high end.
    pub direction: (Axis, bool),
    /// Mean speed at a fixed point below the troughs in m/s, positive in the
    /// direction of the waves. The gas moves with it.
    pub current_m_s: f64,
}

/// sinh(a z) / cosh(a d) and cosh(a z) / cosh(a d) without overflow.
pub(super) fn shape(a: f64, z: f64, d: f64) -> [f64; 2] {
    let grow = (a * (z - d)).exp() / (1. + (-2. * a * d).exp());
    let mirror = (-2. * a * z).exp();
    [grow * (1. - mirror), grow * (1. + mirror)]
}

/// Wave number in 1/m of low waves with an angular frequency in 1/s at a fixed
/// point. An opposing current can stop them.
pub(super) fn wave_number(gravity: f64, depth: f64, current: f64, omega: f64) -> Option<f64> {
    let slow = |k: f64| k * ((gravity / k * (k * depth).tanh()).sqrt() + current) < omega;
    // Short waves against a current have low frequencies too, but their
    // energy moves backwards. Search from the long ones.
    let first = 1e-6 / depth;
    let mut ks = (0..600).map(|i| first * 1.05_f64.powi(i));
    let mut high = ks.find(|&k| !slow(k))?;
    let mut low = high / 1.05;
    for _ in 0..60 {
        let k = 0.5 * (low + high);
        if slow(k) {
            low = k;
        } else {
            high = k;
        }
    }
    Some(0.5 * (low + high))
}

struct Problem {
    gravity: f64,
    height: f64,
    period: f64,
    depth: f64,
    current: f64,
}

impl Problem {
    fn residual(&self, x: &[f64; UNKNOWNS]) -> [f64; UNKNOWNS] {
        let mut r = [0.; UNKNOWNS];
        let k = x[NUMBER];
        for m in 0..=TERMS {
            let z = x[m];
            let phase = PI * m as f64 / TERMS as f64;
            let [mut flow, mut u, mut w] = [-x[SPEED] * z, -x[SPEED], 0.];
            for j in 1..=TERMS {
                let b = x[TERMS + j];
                let a = j as f64 * k;
                let [s, c] = shape(a, z, self.depth);
                let (sin, cos) = (j as f64 * phase).sin_cos();
                flow += b * s * cos;
                u += a * b * c * cos;
                w += a * b * s * sin;
            }
            r[m] = flow + x[FLUX];
            r[TERMS + 1 + m] = 0.5 * (u * u + w * w) + self.gravity * (z - self.depth) - x[HEAD];
        }
        let inner = x[1..TERMS].iter().sum::<f64>();
        let mean = (0.5 * (x[0] + x[TERMS]) + inner) / TERMS as f64;
        r[2 * TERMS + 2] = mean - self.depth;
        r[2 * TERMS + 3] = x[0] - x[TERMS] - self.height;
        r[2 * TERMS + 4] = k * (x[SPEED] + self.current) * self.period - TAU;
        r
    }

    /// Size of the terms in each equation.
    fn scales(&self, x: &[f64; UNKNOWNS]) -> [f64; UNKNOWNS] {
        std::array::from_fn(|i| {
            if i <= TERMS {
                x[SPEED].abs() * self.depth.min(1. / x[NUMBER])
            } else if i <= 2 * TERMS + 1 {
                x[SPEED] * x[SPEED]
            } else if i < 2 * TERMS + 4 {
                self.depth.min(1. / x[NUMBER])
            } else {
                TAU
            }
        })
    }

    fn solve(&self) -> Option<[f64; UNKNOWNS]> {
        let k = wave_number(self.gravity, self.depth, self.current, TAU / self.period)?;
        let speed = (self.gravity / k * (k * self.depth).tanh()).sqrt();
        let mut x = [0.; UNKNOWNS];
        // Raise the waves step by step, so that each start lies close by.
        let rises = 10;
        for rise in 1..=rises {
            let part = Problem {
                height: self.height * f64::from(rise) / f64::from(rises),
                ..*self
            };
            if rise == 1 {
                for (m, z) in x[..=TERMS].iter_mut().enumerate() {
                    let cos = (PI * m as f64 / TERMS as f64).cos();
                    *z = self.depth + 0.5 * part.height * cos;
                }
                x[TERMS + 1] = 0.5 * part.height * speed / (k * self.depth).tanh();
                x[SPEED] = speed;
                x[NUMBER] = k;
                x[FLUX] = speed * self.depth;
                x[HEAD] = 0.5 * speed * speed;
            }
            part.newton(&mut x)?;
        }
        Some(x)
    }

    fn newton(&self, x: &mut [f64; UNKNOWNS]) -> Option<()> {
        for _ in 0..40 {
            let r = self.residual(x);
            let scale = self.scales(x);
            let worst = r
                .iter()
                .zip(scale)
                .fold(0_f64, |m, (r, s)| m.max((r / s).abs()));
            if !worst.is_finite() || x[NUMBER] <= 0. {
                return None;
            }
            if worst < 1e-12 {
                return Some(());
            }
            let mut rows = [[0.; UNKNOWNS + 1]; UNKNOWNS];
            for c in 0..UNKNOWNS {
                let size = match c {
                    0..=TERMS => self.depth.min(1. / x[NUMBER]),
                    SPEED => x[SPEED],
                    NUMBER => x[NUMBER],
                    HEAD => x[SPEED] * x[SPEED],
                    _ => x[SPEED] * self.depth.min(1. / x[NUMBER]),
                };
                let step = 1e-6 * size.abs();
                let mut sides = [*x; 2];
                sides[0][c] -= step;
                sides[1][c] += step;
                let [low, high] = sides.map(|x| self.residual(&x));
                for i in 0..UNKNOWNS {
                    rows[i][c] = (high[i] - low[i]) / (2. * step) / scale[i];
                }
            }
            for i in 0..UNKNOWNS {
                rows[i][UNKNOWNS] = -r[i] / scale[i];
            }
            let step = eliminate(rows)?;
            for (x, step) in x.iter_mut().zip(step) {
                *x += step;
            }
        }
        None
    }
}

/// Solve linear equations by elimination. The last column is the right side.
fn eliminate(mut rows: [[f64; UNKNOWNS + 1]; UNKNOWNS]) -> Option<[f64; UNKNOWNS]> {
    for c in 0..UNKNOWNS {
        let best = (c..UNKNOWNS).max_by(|&i, &j| rows[i][c].abs().total_cmp(&rows[j][c].abs()))?;
        rows.swap(c, best);
        let pivot = rows[c];
        if !pivot[c].is_normal() {
            return None;
        }
        for row in &mut rows[c + 1..] {
            let share = row[c] / pivot[c];
            for (value, pivot) in row[c..].iter_mut().zip(&pivot[c..]) {
                *value -= share * pivot;
            }
        }
    }
    let mut x = [0.; UNKNOWNS];
    for i in (0..UNKNOWNS).rev() {
        let known = (i + 1..UNKNOWNS).map(|j| rows[i][j] * x[j]).sum::<f64>();
        x[i] = (rows[i][UNKNOWNS] - known) / rows[i][i];
    }
    Some(x)
}

impl RegularWave {
    /// Find the waves with these settings. Fails if they are too high or if
    /// an opposing current stops them.
    pub fn new(settings: WaveSettings) -> Result<Self, Error> {
        let WaveSettings {
            height_m: height,
            period_s: period,
            depth_m: depth,
            level_m: level,
            gravity_m_s2: gravity,
            direction: (along, forwards),
            current_m_s: current,
        } = settings;
        let mut pulls = (0..3).filter(|&d| gravity[d] != 0.);
        let (Some(up), None) = (pulls.next(), pulls.next()) else {
            return Err(Error::InvalidSettings);
        };
        let sizes = [height, period, depth, gravity[up].abs()];
        let sound = sizes.iter().all(|x| x.is_normal() && *x > 0.);
        // No wave is higher than about 0.83 of the depth.
        if !sound
            || !level.is_finite()
            || !current.is_finite()
            || up == along.index()
            || height > 0.83 * depth
        {
            return Err(Error::InvalidSettings);
        }
        let problem = Problem {
            gravity: gravity[up].abs(),
            height,
            period,
            depth,
            current,
        };
        let x = problem.solve().ok_or(Error::InvalidSettings)?;
        let surface: [f64; TERMS + 1] = std::array::from_fn(|j| {
            let sum = (0..=TERMS)
                .map(|m| {
                    let end = if m == 0 || m == TERMS { 0.5 } else { 1. };
                    let cos = (PI * (j * m) as f64 / TERMS as f64).cos();
                    end * (x[m] - depth) * cos
                })
                .sum::<f64>();
            let share = if j == 0 || j == TERMS { 1. } else { 2. };
            share * sum / TERMS as f64
        });
        let speeds: [f64; TERMS] =
            std::array::from_fn(|j| (j + 1) as f64 * x[NUMBER] * x[TERMS + 1 + j]);
        // The series no longer converges for waves close to breaking.
        if surface[TERMS].abs() > 1e-3 * height {
            return Err(Error::InvalidSettings);
        }
        Ok(Self {
            along: along.index(),
            sign: if forwards { 1. } else { -1. },
            up,
            upwards: -gravity[up].signum(),
            level,
            depth,
            current,
            number: x[NUMBER],
            omega: TAU / period,
            surface,
            speeds,
        })
    }

    pub fn length_m(&self) -> f64 {
        TAU / self.number
    }

    /// Speed of the crests over the ground.
    pub fn speed_m_s(&self) -> f64 {
        self.omega / self.number
    }

    fn phase(&self, time: f64, p: [f64; 3]) -> f64 {
        self.number * self.sign * p[self.along] - self.omega * time
    }

    /// Height of the surface over that at rest.
    fn rise(&self, phase: f64) -> f64 {
        let terms = self.surface.iter().enumerate();
        terms.map(|(j, a)| a * (j as f64 * phase).cos()).sum()
    }
}

impl Stream for RegularWave {
    fn level_m(&self, time_s: f64, point_m: [f64; 3]) -> f64 {
        self.level + self.upwards * self.rise(self.phase(time_s, point_m))
    }

    fn velocity_m_s(&self, time_s: f64, point_m: [f64; 3]) -> [f64; 3] {
        let phase = self.phase(time_s, point_m);
        let z = self.upwards * (point_m[self.up] - self.level);
        let [mut u, mut w] = [self.current, 0.];
        if z <= self.rise(phase) {
            let z = (z + self.depth).max(0.);
            for (j, speed) in self.speeds.iter().enumerate() {
                let order = (j + 1) as f64;
                let [s, c] = shape(order * self.number, z, self.depth);
                let (sin, cos) = (order * phase).sin_cos();
                u += speed * c * cos;
                w += speed * s * sin;
            }
        }
        let mut velocity = [0.; 3];
        velocity[self.along] = self.sign * u;
        velocity[self.up] = self.upwards * w;
        velocity
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const G: f64 = 9.81;

    fn settings(height: f64, period: f64, depth: f64, current: f64) -> WaveSettings {
        WaveSettings {
            height_m: height,
            period_s: period,
            depth_m: depth,
            level_m: 0.4,
            gravity_m_s2: [0., 0., -G],
            direction: (Axis::X, true),
            current_m_s: current,
        }
    }

    #[test]
    fn low_waves_follow_linear_theory() {
        for (period, depth, current) in [(1., 0.3, 0.), (2., 0.5, 0.4), (1., 5., -0.2)] {
            let wave = RegularWave::new(settings(1e-4, period, depth, current)).unwrap();
            let k = TAU / wave.length_m();
            let own = (G / k * (k * depth).tanh()).sqrt();
            assert!((wave.speed_m_s() / (own + current) - 1.).abs() < 1e-6);
            assert!((wave.level_m(0., [0.; 3]) - 0.4 - 0.5e-4).abs() < 1e-7);
            let u = wave.velocity_m_s(0., [0., 0., 0.4])[0] - current;
            let linear = 0.5e-4 * k * own / (k * depth).tanh();
            assert!((u / linear - 1.).abs() < 1e-3);
        }
    }

    // Check what the solver does not see: the pressure and the motion of the
    // surface between its points, and the volume in each part of the water.
    #[test]
    fn high_waves_keep_volume_and_a_free_surface() {
        for (height, period, depth, current) in [
            (0.08, 1., 0.3, 0.),
            (0.1, 1., 0.6, 0.3),
            (0.12, 2., 0.4, 0.),
            (5., 8., 60., -1.),
        ] {
            let wave = RegularWave::new(settings(height, period, depth, current)).unwrap();
            let (length, speed) = (wave.length_m(), wave.speed_m_s());
            let crest = wave.level_m(0., [0.; 3]);
            let trough = wave.level_m(0., [0.5 * length, 0., 0.]);
            assert!((crest - trough - height).abs() < 1e-9 * height);
            // Crests are higher than troughs are deep.
            assert!(crest - 0.4 > 0.4 - trough);
            let mut heads = [f64::INFINITY, f64::NEG_INFINITY];
            for i in 0..50 {
                let x = length * (f64::from(i) + 0.3) / 50.;
                let level = |x: f64| wave.level_m(0.1, [x, 0., 0.]);
                let z = level(x);
                let [u, _, w] = wave.velocity_m_s(0.1, [x, 0., z - 1e-12]);
                let e = 1e-5 * length;
                let slope = (level(x + e) - level(x - e)) / (2. * e);
                assert!(
                    ((u - speed) * slope - w).abs() < 1e-4 * speed,
                    "{height} {i}"
                );
                let head = 0.5 * ((u - speed).powi(2) + w * w) + G * z;
                heads = [heads[0].min(head), heads[1].max(head)];
                let at = |dx: f64, dz: f64| {
                    wave.velocity_m_s(0.1, [x + dx, 0., trough - 0.1 * depth + dz])
                };
                let volume = at(e, 0.)[0] - at(-e, 0.)[0] + at(0., e)[2] - at(0., -e)[2];
                assert!(volume.abs() < 1e-7 * speed);
            }
            assert!(heads[1] - heads[0] < 1e-4 * speed * speed, "{heads:?}");
            // A period later everything repeats.
            let later = wave.level_m(0.1 + period, [0.7, 0., 0.]);
            assert!((later - wave.level_m(0.1, [0.7, 0., 0.])).abs() < 1e-9 * height);
            assert_eq!(
                wave.velocity_m_s(0., [0., 0., crest + 0.1]),
                [current, 0., 0.]
            );
        }
    }

    #[test]
    fn waves_run_along_the_chosen_axis() {
        let base = settings(0.05, 1., 0.3, 0.1);
        let wave = RegularWave::new(base).unwrap();
        let turned = RegularWave::new(WaveSettings {
            gravity_m_s2: [0., G, 0.],
            direction: (Axis::Z, false),
            level_m: -0.2,
            ..base
        })
        .unwrap();
        for (x, z) in [(0.1, 0.01), (0.6, -0.1), (0.9, -0.29), (0.2, 0.2)] {
            let [u, _, w] = wave.velocity_m_s(0.3, [x, 0., 0.4 + z]);
            assert_eq!(wave.level_m(0.3, [x, 0., 0.]) - 0.4 > z, w != 0.);
            let other = turned.velocity_m_s(0.3, [0., -0.2 - z, -x]);
            let expected = [0., -w, -u];
            for c in 0..3 {
                assert!((other[c] - expected[c]).abs() < 1e-12);
            }
        }
    }

    #[test]
    fn impossible_waves_are_refused() {
        // Too steep, too high for the depth, stopped by the current.
        for bad in [
            settings(0.3, 1., 5., 0.),
            settings(0.27, 3., 0.3, 0.),
            settings(0.01, 1., 5., -2.),
            settings(-0.01, 1., 5., 0.),
        ] {
            assert_eq!(
                RegularWave::new(bad),
                Err(Error::InvalidSettings),
                "{bad:?}"
            );
        }
        let mut bad = settings(0.01, 1., 1., 0.);
        bad.direction.0 = Axis::Z;
        assert_eq!(RegularWave::new(bad), Err(Error::InvalidSettings));
    }
}
