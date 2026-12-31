//! Irregular waves with the spectrum of a sea under wind.
use super::{
    Error, Stream,
    wave::{shape, wave_number},
};
use crate::Axis;
use std::f64::consts::TAU;

/// Waves of many periods that run along an axis. They add up as low waves do.
#[derive(Debug, Clone, PartialEq)]
pub struct Sea {
    along: usize,
    sign: f64,
    up: usize,
    upwards: f64,
    level: f64,
    depth: f64,
    current: f64,
    waves: Vec<Component>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Component {
    /// Height above the surface at rest in m.
    amplitude: f64,
    /// Largest horizontal speed at the surface at rest in m/s.
    speed: f64,
    number: f64,
    omega: f64,
    phase: f64,
}

/// Strength and place of a [Sea] with the JONSWAP spectrum.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SeaSettings {
    /// Four times the standard deviation of the surface in m.
    pub significant_height_m: f64,
    /// Period of the waves that carry the most energy in s.
    pub peak_period_s: f64,
    /// Factor on the energy at the peak from 1 to 10. A sea under steady wind
    /// that still grows has 3.3, and 1 gives the spectrum of Pierson and
    /// Moskowitz for a sea that is fully grown.
    pub peakedness: f64,
    /// Depth of the water at rest in m.
    pub depth_m: f64,
    /// Position of the surface at rest along the axis of gravity in m.
    pub level_m: f64,
    /// In m/s². Must follow one axis.
    pub gravity_m_s2: [f64; 3],
    /// Horizontal axis, and whether the waves run towards its high end.
    pub direction: (Axis, bool),
    /// Speed of the water and the gas in m/s, positive in the direction of
    /// the waves.
    pub current_m_s: f64,
    /// Number of waves from 10 to 1000. More of them take longer to repeat.
    pub components: usize,
    /// Another number gives another sea with the same spectrum.
    pub seed: u64,
}

/// The spectrum covers these multiples of the peak frequency. The rest of the
/// energy belongs to waves too short for most grids.
const RANGE: [f64; 2] = [0.5, 3.];
/// Points of the integral in each part of the spectrum.
const PARTS: u32 = 50;

/// Numbers from 0 to 1. See <https://doi.org/10.1145/2714064.2660195>.
struct Random(u64);

impl Random {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 11) as f64 / (1_u64 << 53) as f64
    }
}

/// Energy at a multiple of the peak frequency without its unit.
fn jonswap(f: f64, peakedness: f64) -> f64 {
    let width = if f <= 1. { 0.07 } else { 0.09 };
    let near = (-0.5 * ((f - 1.) / width).powi(2)).exp();
    f.powi(-5) * (-1.25 * f.powi(-4)).exp() * peakedness.powf(near)
}

impl Sea {
    /// Fails if an opposing current stops one of the waves.
    pub fn new(settings: SeaSettings) -> Result<Self, Error> {
        let SeaSettings {
            significant_height_m: height,
            peak_period_s: period,
            peakedness,
            depth_m: depth,
            level_m: level,
            gravity_m_s2: gravity,
            direction: (along, forwards),
            current_m_s: current,
            components,
            seed,
        } = settings;
        let mut pulls = (0..3).filter(|&d| gravity[d] != 0.);
        let (Some(up), None) = (pulls.next(), pulls.next()) else {
            return Err(Error::InvalidSettings);
        };
        let sizes = [height, period, depth, gravity[up].abs()];
        if !sizes.iter().all(|x| x.is_normal() && *x > 0.)
            || !(1. ..=10.).contains(&peakedness)
            || !(10..=1000).contains(&components)
            || !level.is_finite()
            || !current.is_finite()
            || up == along.index()
            || height > 0.6 * depth
        {
            return Err(Error::InvalidSettings);
        }
        let mut random = Random(seed);
        // Equal parts of the spectrum. A frequency at random in each of them
        // keeps the sea from repeating itself after a short time.
        let width = (RANGE[1] - RANGE[0]) / components as f64;
        let mut waves = Vec::with_capacity(components);
        let mut total = 0.;
        for i in 0..components {
            let low = RANGE[0] + i as f64 * width;
            let step = width / f64::from(PARTS);
            let energy = (0..PARTS)
                .map(|j| step * jonswap(low + (f64::from(j) + 0.5) * step, peakedness))
                .sum::<f64>();
            total += energy;
            let omega = TAU / period * (low + random.next() * width);
            let number = wave_number(gravity[up].abs(), depth, current, omega)
                .ok_or(Error::InvalidSettings)?;
            waves.push(Component {
                amplitude: energy,
                speed: 0.,
                number,
                omega,
                phase: TAU * random.next(),
            });
        }
        // The square of the standard deviation is half the sum of the squares
        // of the amplitudes.
        for wave in &mut waves {
            wave.amplitude = 0.25 * height * (2. * wave.amplitude / total).sqrt();
            let own = wave.omega - wave.number * current;
            wave.speed = wave.amplitude * own / (wave.number * depth).tanh();
        }
        Ok(Self {
            along: along.index(),
            sign: if forwards { 1. } else { -1. },
            up,
            upwards: -gravity[up].signum(),
            level,
            depth,
            current,
            waves,
        })
    }

    fn rise(&self, time: f64, p: [f64; 3]) -> f64 {
        let x = self.sign * p[self.along];
        let waves = self.waves.iter();
        waves
            .map(|w| w.amplitude * (w.number * x - w.omega * time + w.phase).cos())
            .sum()
    }
}

impl Stream for Sea {
    fn level_m(&self, time_s: f64, point_m: [f64; 3]) -> f64 {
        self.level + self.upwards * self.rise(time_s, point_m)
    }

    fn velocity_m_s(&self, time_s: f64, point_m: [f64; 3]) -> [f64; 3] {
        let x = self.sign * point_m[self.along];
        let z = self.upwards * (point_m[self.up] - self.level);
        let rise = self.rise(time_s, point_m);
        let [mut u, mut w] = [self.current, 0.];
        if z <= rise {
            // Short waves would grow without bounds towards the crests of long
            // ones. Stretch the depth so that the speeds at the surface are
            // those at rest, after Wheeler.
            let z = self.depth * ((z + self.depth) / (rise + self.depth)).clamp(0., 1.);
            for wave in &self.waves {
                let [s, c] = shape(wave.number, z, self.depth);
                let phase = wave.number * x - wave.omega * time_s + wave.phase;
                let (sin, cos) = phase.sin_cos();
                u += wave.speed * c * cos;
                w += wave.speed * s * sin;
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

    const BASE: SeaSettings = SeaSettings {
        significant_height_m: 0.04,
        peak_period_s: 1.2,
        peakedness: 3.3,
        depth_m: 0.6,
        level_m: 0.1,
        gravity_m_s2: [0., 0., -9.81],
        direction: (Axis::X, true),
        current_m_s: 0.,
        components: 100,
        seed: 7,
    };

    #[test]
    fn the_surface_has_the_height_and_the_period_of_the_spectrum() {
        for (peakedness, current) in [(1., 0.), (3.3, 0.2)] {
            let sea = Sea::new(SeaSettings {
                peakedness,
                current_m_s: current,
                ..BASE
            })
            .unwrap();
            let squares = sea.waves.iter().map(|w| w.amplitude * w.amplitude);
            assert!((4. * (0.5 * squares.sum::<f64>()).sqrt() - 0.04).abs() < 1e-14);
            // The same from the level at one place over 800 peak periods.
            let [mut mean, mut square] = [0.; 2];
            let count = 40_000;
            for i in 0..count {
                let rise = sea.level_m(0.024 * f64::from(i), [0.3, 0., 0.]) - 0.1;
                mean += rise / f64::from(count);
                square += rise * rise / f64::from(count);
            }
            let height = 4. * square.sqrt();
            assert!(mean.abs() < 1e-4, "{mean}");
            assert!((height / 0.04 - 1.).abs() < 0.02, "{height}");
            let largest = |a: &&Component, b: &&Component| a.amplitude.total_cmp(&b.amplitude);
            let peak = sea.waves.iter().max_by(largest).unwrap();
            assert!((peak.omega * 1.2 / TAU - 1.).abs() < 0.03);
        }
    }

    #[test]
    fn water_keeps_its_volume_and_moves_with_the_surface() {
        let sea = Sea::new(SeaSettings {
            significant_height_m: 1e-4,
            current_m_s: 0.1,
            ..BASE
        })
        .unwrap();
        let e = 1e-5;
        for i in 0..40 {
            let (t, x) = (0.31 * f64::from(i), 0.17 * f64::from(i));
            let level = |t: f64, x: f64| sea.level_m(t, [x, 0., 0.]);
            let [u, _, w] = sea.velocity_m_s(t, [x, 0., level(t, x) - 1e-12]);
            let rate = (level(t + e, x) - level(t - e, x)) / (2. * e);
            let slope = (level(t, x + e) - level(t, x - e)) / (2. * e);
            assert!((rate + u * slope - w).abs() < 2e-3 * 1e-4 * TAU);
            let at = |dx: f64, dz: f64| sea.velocity_m_s(t, [x + dx, 0., -0.2 + dz]);
            let volume = at(e, 0.)[0] - at(-e, 0.)[0] + at(0., e)[2] - at(0., -e)[2];
            assert!(volume.abs() / (2. * e) < 1e-2 * 1e-4 * TAU);
        }
    }

    #[test]
    fn a_seed_gives_the_same_sea_again() {
        let sea = Sea::new(BASE).unwrap();
        assert_eq!(Sea::new(BASE).unwrap(), sea);
        assert_ne!(Sea::new(SeaSettings { seed: 8, ..BASE }).unwrap(), sea);
    }

    #[test]
    fn impossible_seas_are_refused() {
        for bad in [
            SeaSettings {
                peakedness: 0.5,
                ..BASE
            },
            SeaSettings {
                components: 5,
                ..BASE
            },
            SeaSettings {
                current_m_s: -1.,
                ..BASE
            },
            SeaSettings {
                depth_m: 0.05,
                ..BASE
            },
            SeaSettings {
                peak_period_s: f64::NAN,
                ..BASE
            },
            SeaSettings {
                direction: (Axis::Z, true),
                ..BASE
            },
        ] {
            assert_eq!(Sea::new(bad), Err(Error::InvalidSettings), "{bad:?}");
        }
    }
}
