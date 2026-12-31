//! Flow from upstream that changes with time and place, such as waves that
//! run into a tank.
use super::{
    VoxelMaterialError as Error, VoxelMaterialState as State, allocate, checked, inlet::Profile,
};
use crate::Axis;
use std::sync::Arc;

mod sea;
mod wave;
pub use sea::{Sea, SeaSettings};
pub use wave::{RegularWave, WaveSettings};

/// Undisturbed flow of a liquid with a surface below a gas.
pub trait Stream: Send + Sync + std::fmt::Debug {
    /// Position of the surface along the axis of gravity in m, above or below
    /// `point_m`.
    fn level_m(&self, time_s: f64, point_m: [f64; 3]) -> f64;

    /// Velocity in m/s of the liquid below the surface and of the gas above.
    fn velocity_m_s(&self, time_s: f64, point_m: [f64; 3]) -> [f64; 3];
}

/// A stream on one end of the tank.
#[derive(Debug, Clone)]
pub(super) struct Inlet {
    pub stream: Arc<dyn Stream>,
    axis: Axis,
    side: usize,
    vertical: usize,
    down: bool,
}

impl Inlet {
    pub fn new(
        state: &State,
        gravity: [f64; 3],
        (axis, side): (Axis, usize),
        stream: Arc<dyn Stream>,
    ) -> Result<Self, Error> {
        let mut pulls = (0..3).filter(|&d| gravity[d] != 0.);
        let (Some(vertical), None) = (pulls.next(), pulls.next()) else {
            return Err(Error::InvalidSettings);
        };
        let inlet = state.open.0[axis.index()][side].and_then(|f| f.prescribed_speed(side));
        if inlet.is_none() || vertical == axis.index() || !gravity[vertical].is_finite() {
            return Err(Error::InvalidSettings);
        }
        Ok(Self {
            stream,
            axis,
            side,
            vertical,
            down: gravity[vertical] < 0.,
        })
    }

    /// Speeds and liquid fractions on the faces of the inlet at one time.
    pub fn at(&self, state: &State, time: f64) -> Result<Profile, Error> {
        let grid = state.geometry();
        let (d, v) = (self.axis.index(), self.vertical);
        let [a, b] = [(d + 1) % 3, (d + 2) % 3];
        let n = grid.counts();
        let stretch = state.stretch.as_deref();
        let plane = |c: usize, i: usize| match stretch {
            Some(s) => s.plane(c, i),
            None => grid.origin()[c] + i as f64 * grid.spacing()[c],
        };
        // The fluid has one speed on each face. Where the surface crosses it,
        // take that of the liquid so that the right volume enters.
        let sample = |component: usize, p: [usize; 3]| -> Result<(f64, f64), Error> {
            let mut low = [0.; 3];
            let mut high = low;
            for c in 0..3 {
                [low[c], high[c]] = if c == d {
                    [plane(c, self.side * n[c]); 2]
                } else if c == component {
                    [plane(c, p[c]); 2]
                } else {
                    [plane(c, p[c]), plane(c, p[c] + 1)]
                };
            }
            let mut middle = [0, 1, 2].map(|c| 0.5 * low[c] + 0.5 * high[c]);
            let level = checked(self.stream.level_m(time, middle))?;
            let height = high[v] - low[v];
            let wet = if height > 0. {
                let below = ((level - low[v]) / height).clamp(0., 1.);
                if self.down { below } else { 1. - below }
            } else if (level > low[v]) == self.down {
                1.
            } else {
                0.
            };
            if wet > 0. && wet < 1. {
                let end = if self.down { low[v] } else { high[v] };
                middle[v] = 0.5 * end + 0.5 * level;
            }
            let speed = self.stream.velocity_m_s(time, middle)[component];
            Ok((checked(speed)?, wet))
        };
        let mut values: [Vec<f64>; 3] = Default::default();
        let mut fraction = allocate(n[a] * n[b])?;
        for component in Axis::ALL {
            let c = component.index();
            let dims = grid.face_counts(component);
            values[c] = allocate(dims[a] * dims[b])?;
            for (i, value) in values[c].iter_mut().enumerate() {
                let mut p = [0; 3];
                [p[a], p[b]] = [i % dims[a], i / dims[a]];
                p[d] = if c == d {
                    self.side * n[d]
                } else {
                    self.side * (n[d] - 1)
                };
                let (speed, wet) = sample(c, p)?;
                if c == d {
                    fraction[i] = wet;
                }
                // Walls beside the inlet and solids in it stay closed.
                let blocked = || state.solid().is_some_and(|s| s.blocks_face(component, p));
                if state.face_active(component, p) || (c == d && !blocked()) {
                    *value = speed;
                }
            }
        }
        Profile::changing((self.axis, self.side), values, fraction)
    }
}
