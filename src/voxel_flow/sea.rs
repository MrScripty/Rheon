//! Waves that fill a tank, and zones along its sides that keep them up.
//!
//! In a zone a force pulls the water towards the speeds of the given waves.
//! Waves that a body sends out fade there, while the given ones pass. The
//! surface follows from the speeds, so that no water comes or goes.
use super::{
    Fields, FlowError, FlowSettings, VoxelFlow,
    grid::{End, PAD},
    surface::{Edge, Surface},
};
use crate::parallel::{for_each_row_of, map_costly};
use std::f64::consts::{PI, TAU};

/// A wave of small height on water of the depth of the tank.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlowWave {
    /// Half of the height from trough to crest.
    pub amplitude_m: f64,
    pub length_m: f64,
    /// Direction in which the wave runs, from X to Y.
    pub heading_rad: f64,
    /// A crest starts at the origin of X and Y if this is zero.
    pub phase_rad: f64,
}

impl FlowWave {
    /// Time in s between two crests at a place at rest in the water.
    pub fn period_s(&self, gravity_m_s2: f64, depth_m: f64) -> f64 {
        TAU / rate(TAU / self.length_m, gravity_m_s2, depth_m)
    }

    fn valid(&self) -> bool {
        let Self {
            amplitude_m: a,
            length_m: l,
            ..
        } = *self;
        // Higher waves than this break.
        (0. ..=0.071 * l).contains(&a)
            && l.is_normal()
            && self.heading_rad.is_finite()
            && self.phase_rad.is_finite()
    }
}

fn rate(number: f64, gravity: f64, depth: f64) -> f64 {
    (gravity * number * (number * depth).tanh()).sqrt()
}

/// What the water does far from the bodies.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FlowSea {
    /// Waves that add up, or none for still water.
    pub waves: Vec<FlowWave>,
    /// Widths in m of the zones at the low and the high end of X and of Y.
    /// A zone swallows waves up to about two thirds of its width. Zero means
    /// none.
    pub zones_m: [[f64; 2]; 2],
}

/// A wave in the frame of the tank.
#[derive(Clone, Copy, Debug)]
pub(super) struct Part {
    pub amplitude: f64,
    /// Turns per length along X and Y, and in all.
    pub along: [f64; 2],
    pub number: f64,
    /// Rate at rest in the water, and in the tank.
    pub rate: f64,
    pub met: f64,
    pub phase: f64,
}

#[derive(Clone, Debug)]
pub(super) struct Sea {
    pub parts: Vec<Part>,
    pub depth: f64,
    pub level: f64,
    /// Speed along X of the water without waves.
    pub stream: f64,
    /// Ends of the tank, widths of the zones, and how fast they pull at most.
    pub ends: [[f64; 2]; 2],
    pub zones: [[f64; 2]; 2],
    pub pulls: [[f64; 2]; 2],
    /// Time of the speeds around the tank.
    pub now: f64,
}

/// Place of the middle of a cell, or of its low side along an axis.
fn place(f: &Fields, d: usize, c: [isize; 3]) -> [f64; 3] {
    std::array::from_fn(|e| {
        let half = if e == d { 0. } else { 0.5 };
        f.patch.origin[e] + (c[e] as f64 + half) * f.patch.h
    })
}

impl Sea {
    fn new(
        sea: &FlowSea,
        set: &FlowSettings,
        tank: &Fields,
        gravity: f64,
        level: f64,
    ) -> Option<Self> {
        let p = &tank.patch;
        let depth = level - p.origin[2];
        let ends: [[f64; 2]; 2] = std::array::from_fn(|d| {
            let low = p.origin[d];
            [low, low + p.shape.n[d] as f64 * p.h]
        });
        let fits = |d: usize| {
            let [a, b] = sea.zones_m[d];
            a >= 0. && b >= 0. && a + b <= ends[d][1] - ends[d][0]
        };
        if depth <= 0. || !(fits(0) && fits(1)) || !sea.waves.iter().all(FlowWave::valid) {
            return None;
        }
        let stream = if p.ends[0][0] == End::Inlet {
            set.speed_m_s
        } else {
            0.
        };
        let parts = sea.waves.iter().map(|w| {
            let number = TAU / w.length_m;
            let (sin, cos) = w.heading_rad.sin_cos();
            let rate = rate(number, gravity, depth);
            Part {
                amplitude: w.amplitude_m,
                along: [number * cos, number * sin],
                number,
                rate,
                met: rate + stream * number * cos,
                phase: w.phase_rad,
            }
        });
        // The best strength grows with the rate of the waves, which a zone is
        // made for.
        let pull = |width: f64| {
            if width > 0. {
                PI * rate(TAU * 1.5 / width, gravity, depth)
            } else {
                0.
            }
        };
        Some(Self {
            parts: parts.collect(),
            depth,
            level,
            stream,
            ends,
            zones: sea.zones_m,
            pulls: sea.zones_m.map(|z| z.map(pull)),
            now: 0.,
        })
    }

    /// Cosine and sine of the angle of a wave.
    fn turn(part: &Part, [x, y]: [f64; 2], time: f64) -> [f64; 2] {
        let angle = part.along[0] * x + part.along[1] * y - part.met * time + part.phase;
        let (sin, cos) = angle.sin_cos();
        [cos, sin]
    }

    /// Speed along an axis over the cosine or the sine, at a height above the
    /// level. Above it the speed stays the same.
    fn size(&self, part: &Part, d: usize, z: f64) -> f64 {
        let (k, z) = (part.number, z.min(0.));
        let (down, up) = ((k * z).exp(), (-k * (z + 2. * self.depth)).exp());
        let all = part.amplitude * part.rate / (1. - (-2. * k * self.depth).exp());
        match d {
            2 => all * (down - up),
            _ => all * (down + up) * part.along[d] / k,
        }
    }

    /// Height of the water above the level.
    fn height(&self, at: [f64; 2], time: f64) -> f64 {
        let each = self.parts.iter();
        each.map(|p| p.amplitude * Self::turn(p, at, time)[0]).sum()
    }

    /// Speed of the waves and the stream, where there is water.
    fn speed(&self, d: usize, at: [f64; 3], h: f64, time: f64) -> f64 {
        let (flat, z) = ([at[0], at[1]], at[2] - self.level);
        let wet = ((self.height(flat, time) - z) / h + 0.5).clamp(0., 1.);
        let each = self.parts.iter();
        let waves: f64 = each
            .map(|p| self.size(p, d, z) * Self::turn(p, flat, time)[usize::from(d == 2)])
            .sum();
        wet * waves + if d == 0 { self.stream } else { 0. }
    }

    /// How fast the zones pull at a place, per s.
    fn pull(&self, at: [f64; 2]) -> f64 {
        let mut most = 0f64;
        for (d, x) in at.into_iter().enumerate() {
            for side in [0, 1] {
                let width = self.zones[d][side];
                if width > 0. {
                    let part = (1. - (x - self.ends[d][side]).abs() / width).clamp(0., 1.);
                    most = most.max(self.pulls[d][side] * part * part);
                }
            }
        }
        most
    }

    /// Let the water enter with the speeds of the waves.
    pub fn enter(&self, f: &mut Fields) {
        if f.patch.ends[0][0] != End::Inlet || self.parts.is_empty() {
            return;
        }
        let s = f.patch.shape;
        for d in 0..3 {
            for k in 0..s.m[2] {
                for j in 0..s.m[1] {
                    for i in 0..PAD + usize::from(d == 0) {
                        let c = [i, j, k].map(|v| v as isize - PAD as isize);
                        let speed = self.speed(d, place(f, d, c), f.patch.h, self.now);
                        f.u[d][s.at(c)] = speed;
                    }
                }
            }
        }
    }

    /// Let the water enter at the height of the waves.
    pub fn raise(&self, f: &Fields, surface: &mut Surface, time: f64) {
        if self.parts.is_empty() {
            return;
        }
        let (s, h) = (f.patch.shape, f.patch.h);
        for (to, from) in &mut surface.edges {
            if let Edge::Value(v) = from {
                let c = [*to % s.m[0], *to / s.m[0] % s.m[1], *to / s.stride[2]];
                let [x, y, z] = place(f, 3, c.map(|v| v as isize - PAD as isize));
                let high = self.height([x, y], time) + self.level;
                *v = ((high - z) / h + 0.5).clamp(0., 1.);
            }
        }
    }

    /// Pull the water of the zones towards the waves over a step.
    pub fn ease(&self, f: &mut Fields, water: &[f64], dt: f64) {
        let (s, h, count) = (f.patch.shape, f.patch.h, self.parts.len());
        for d in 0..3 {
            let wide = s.n[0] + usize::from(d == 0);
            let tall = s.n[1] + usize::from(d == 1);
            let at = |i: usize, j: usize| {
                let [x, y, _] = place(f, d, [i as isize, j as isize, 0]);
                [x, y]
            };
            let rows = map_costly(tall, |j| {
                let pulls: Vec<f64> = (0..wide).map(|i| self.pull(at(i, j))).collect();
                let mut turns = vec![0.; wide * count];
                for (i, out) in turns.chunks_mut(count.max(1)).enumerate() {
                    if pulls[i] > 0. {
                        for (out, p) in out.iter_mut().zip(&self.parts) {
                            *out = Self::turn(p, at(i, j), self.now)[usize::from(d == 2)];
                        }
                    }
                }
                (pulls, turns)
            });
            if rows.iter().all(|(pulls, _)| pulls.iter().all(|&v| v == 0.)) {
                continue;
            }
            let (open, stream) = (&f.open[d], if d == 0 { self.stream } else { 0. });
            let (origin, t) = (f.patch.origin[2], s.stride[d]);
            let layers = PAD..PAD + s.n[2] + usize::from(d == 2);
            for_each_row_of(&mut f.u[d], s.plane(), |k, plane| {
                if !layers.contains(&k) {
                    return;
                }
                let half = if d == 2 { 0. } else { 0.5 };
                let z = origin + ((k - PAD) as f64 + half) * h - self.level;
                let each = self.parts.iter();
                let sizes: Vec<f64> = each.map(|p| self.size(p, d, z)).collect();
                for (j, (pulls, turns)) in rows.iter().enumerate() {
                    for (i, &pull) in pulls.iter().enumerate() {
                        let q = s.at([i as isize, j as isize, (k - PAD) as isize]);
                        let wet = 0.5 * (water[q] + water[q - t]).clamp(0., 2.);
                        if pull == 0. || wet == 0. || open[q] <= 0. {
                            continue;
                        }
                        let turns = &turns[i * count..][..count];
                        let waves = sizes.iter().zip(turns).map(|(a, b)| a * b);
                        let given = waves.sum::<f64>() + stream;
                        let part = dt * pull * wet;
                        let u = &mut plane[q - k * s.plane()];
                        *u = (*u + part * given) / (1. + part);
                    }
                }
            });
        }
    }

    /// Fill a box with the waves and add their speeds.
    fn fill(&self, f: &mut Fields, surface: &mut Surface) {
        const N: usize = 4;
        let (s, h) = (f.patch.shape, f.patch.h);
        let origin = f.patch.origin;
        let heights = map_costly(s.n[1], |j| {
            let column = |i: usize| -> [f64; N * N] {
                std::array::from_fn(|k| {
                    let [x, y] = [k % N, k / N].map(|v| (v as f64 + 0.5) / N as f64);
                    let at = [
                        origin[0] + (i as f64 + x) * h,
                        origin[1] + (j as f64 + y) * h,
                    ];
                    self.height(at, 0.) + self.level
                })
            };
            (0..s.n[0]).map(column).collect::<Vec<_>>()
        });
        for_each_row_of(&mut surface.f, s.plane(), |k, plane| {
            let Some(layer) = k.checked_sub(PAD).filter(|&k| k < s.n[2]) else {
                return;
            };
            let low = origin[2] + layer as f64 * h;
            for (j, row) in heights.iter().enumerate() {
                for (i, column) in row.iter().enumerate() {
                    let q = s.at([i as isize, j as isize, layer as isize]);
                    let sum: f64 = column.iter().map(|v| ((v - low) / h).clamp(0., 1.)).sum();
                    plane[q - k * s.plane()] = sum / (N * N) as f64;
                }
            }
        });
        let u = std::array::from_fn(|d| {
            let mut u = std::mem::take(&mut f.u[d]);
            let stream = if d == 0 { self.stream } else { 0. };
            let n: [usize; 3] = std::array::from_fn(|e| s.n[e] + usize::from(e == d));
            for_each_row_of(&mut u, s.plane(), |k, plane| {
                let Some(layer) = k.checked_sub(PAD).filter(|&k| k < n[2]) else {
                    return;
                };
                for j in 0..n[1] {
                    for i in 0..n[0] {
                        let c = [i, j, layer].map(|v| v as isize);
                        let q = s.at(c);
                        if f.open[d][q] > 0. {
                            let wave = self.speed(d, place(f, d, c), h, 0.) - stream;
                            plane[q - k * s.plane()] += wave;
                        }
                    }
                }
            });
            u
        });
        f.u = u;
    }
}

impl VoxelFlow {
    /// Fill the tank with waves and keep them up at its sides. Call this
    /// before the first step and before [Self::use_cuda]. Needs
    /// [FlowSettings::surface].
    pub fn set_sea(&mut self, sea: &FlowSea) -> Result<(), FlowError> {
        #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
        if self.device.is_some() {
            return Err(FlowError::InvalidSettings);
        }
        let (Some(set), true) = (self.settings.surface, self.time == 0.) else {
            return Err(FlowError::InvalidSettings);
        };
        let sea = Sea::new(
            sea,
            &self.settings,
            &self.levels[0],
            set.gravity_m_s2,
            set.level_m,
        )
        .ok_or(FlowError::InvalidSettings)?;
        let Some(water) = &mut self.water else {
            return Err(FlowError::InvalidSettings);
        };
        for (f, surface) in self.levels.iter_mut().zip(&mut water.boxes) {
            sea.fill(f, surface);
            sea.raise(f, surface, 0.);
        }
        water.exchange(&self.levels);
        self.sea = Some(sea);
        self.load_water();
        self.exchange();
        self.project(1e-3 * self.settings.tolerance, &[])?;
        for f in &mut self.levels {
            f.p.fill(0.);
        }
        Ok(())
    }
}
