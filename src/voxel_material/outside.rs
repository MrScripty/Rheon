//! Still water outside of the openings of a tank, such as a river, a lake or
//! the sea. Fluid enters through an opening as water below the level and as
//! gas above it, and the pressure outside grows with the depth.
use super::{VoxelMaterialError as Error, VoxelMaterialState as State, checked};
use crate::Axis;

/// Values by layer across the vertical axis and on its two ends.
#[derive(Debug, PartialEq)]
pub(crate) struct Outside {
    axis: usize,
    level_m: f64,
    /// Share of each layer that lies below the level.
    fraction: Vec<f64>,
    /// Pressure in the middle of each layer over that at the level, in Pa.
    head: Vec<f64>,
    ends: [(f64, f64); 2],
}

/// The water outside of each `[X/Y/Z][low/high]` opening.
pub(crate) type Levels = [[Option<std::sync::Arc<Outside>>; 2]; 3];

impl Outside {
    /// `level_m` is a position along the axis of gravity, which must be one of
    /// the three axes of the tank.
    pub fn new(state: &State, gravity: [f64; 3], level_m: f64) -> Result<Self, Error> {
        let mut pulls = (0..3).filter(|&d| gravity[d] != 0.);
        let (Some(axis), None) = (pulls.next(), pulls.next()) else {
            return Err(Error::InvalidSettings);
        };
        if !level_m.is_finite() || !gravity[axis].is_finite() {
            return Err(Error::InvalidSettings);
        }
        let grid = state.geometry();
        let (n, h) = (grid.counts()[axis], grid.spacing()[axis]);
        let stretch = state.stretch.as_deref();
        let plane = |i: usize| match stretch {
            Some(s) => s.plane(axis, i),
            None => grid.origin()[axis] + i as f64 * h,
        };
        let down = gravity[axis] < 0.;
        let below = |x: f64| if down { x < level_m } else { x > level_m };
        let fraction = (0..n)
            .map(|k| {
                let [low, high] = [plane(k), plane(k + 1)];
                let part = ((level_m - low) / (high - low)).clamp(0., 1.);
                if down { part } else { 1. - part }
            })
            .collect::<Vec<_>>();
        // Count layers from the top down. Sum the weight of the fluid as the
        // faces between the layers feel it. A tank at the same level then
        // stays at rest.
        let order = |k: usize| if down { n - 1 - k } else { k };
        let weight = |k: usize| state.materials.density(fraction[k]) * gravity[axis].abs();
        let width = |k: usize| plane(k + 1) - plane(k);
        let top = order(0);
        let middle = 0.5 * plane(top) + 0.5 * plane(top + 1);
        let depth = if down {
            level_m - middle
        } else {
            middle - level_m
        };
        let density = if depth > 0. {
            state.materials.liquid().density()
        } else {
            state.materials.gas().density()
        };
        let mut head = vec![0.; n];
        head[top] = checked(density * gravity[axis].abs() * depth)?;
        for i in 1..n {
            let [last, k] = [i - 1, i].map(order);
            let step = 0.5 * width(last) * weight(last) + 0.5 * width(k) * weight(k);
            head[k] = checked(head[last] + step)?;
        }
        let ends = [0, 1].map(|side| {
            let k = side * (n - 1);
            let deeper = (side == 0) == down;
            let wet = if below(plane(side * n)) { 1. } else { 0. };
            // Half a voxel beyond the opening. See [State::inertia_outside].
            let beyond = state.materials.density(wet) * gravity[axis].abs();
            let step = 0.5 * width(k) * (weight(k) + beyond);
            let head = if deeper {
                head[k] + step
            } else {
                head[k] - step
            };
            (wet, head)
        });
        Ok(Self {
            axis,
            level_m,
            fraction,
            head,
            ends,
        })
    }

    pub fn level_m(&self) -> f64 {
        self.level_m
    }

    /// Liquid fraction and extra pressure in Pa outside of a face on an end of
    /// axis `d`.
    pub fn at(&self, d: usize, high: bool, p: [usize; 3]) -> (f64, f64) {
        if d == self.axis {
            self.ends[usize::from(high)]
        } else {
            let k = p[self.axis];
            (self.fraction[k], self.head[k])
        }
    }
}

impl State {
    /// Whether still water with a surface lies outside of a pressure opening.
    /// It enters without any speed along the opening. An eddy there would
    /// otherwise feed itself with the fluid that it draws in.
    pub(super) fn still_outside(&self, d: usize, high: bool) -> bool {
        let side = usize::from(high);
        self.outside[d][side].is_some()
            && self.open.0[d][side].is_some_and(|face| face.pressure().is_some())
    }

    /// Density of the fluid outside of an opening in kg/m³ that moves with the
    /// fluid in the last half voxel. The pressure outside then belongs to a
    /// point half a voxel beyond the opening, as inside of the tank. Without
    /// this, still water outside would hurl away the gas in a wave trough that
    /// arrives at an outlet.
    pub(super) fn inertia_outside(&self, d: usize, high: bool, p: [usize; 3]) -> f64 {
        let outside = self.outside[d][usize::from(high)].as_ref();
        outside.map_or(0., |o| self.materials.density(o.at(d, high, p).0))
    }

    /// Push the fluid in the openings with the weight of the fluid outside. A
    /// projection knows one pressure for each opening. The rest of the
    /// pressure outside changes the speed there just as it would in the
    /// projection, so it can go first.
    ///
    /// The fluid outside is at rest. What enters at speed u has used up the
    /// pressure ρ u² / 2 to reach it, so that the level is the total head of
    /// the flow. Fluid that leaves loses its motion outside. `before` is the
    /// flow at the start of the step.
    pub(super) fn push_openings(&mut self, before: &State, dt: f64) -> Result<(), Error> {
        let grid = self.grid.clone();
        for axis in Axis::ALL {
            let d = axis.index();
            let n = grid.counts();
            for high in [false, true] {
                let open = self.open.0[d][usize::from(high)];
                if open.and_then(|face| face.pressure()).is_none() {
                    continue;
                }
                let Some(outside) = self.outside[d][usize::from(high)].clone() else {
                    continue;
                };
                let [a, b] = [(d + 1) % 3, (d + 2) % 3];
                for i in 0..n[a] * n[b] {
                    let mut p = [0; 3];
                    [p[a], p[b]] = [i % n[a], i / n[a]];
                    let mut cell = p;
                    if high {
                        [p[d], cell[d]] = [n[d], n[d] - 1];
                    }
                    if !self.face_active(axis, p) {
                        continue;
                    }
                    let cell = grid.cell_unchecked(cell);
                    let gap = self.stretch.as_ref().map_or(1., |s| s.gap(d, p[d]));
                    // The projection counts half a voxel on both sides.
                    let entering = self.inertia_outside(d, high, p);
                    let density = self.materials.density(self.liquid_fraction[cell]) + entering;
                    let inertia = density * (0.5 * gap * grid.spacing()[d]);
                    let push = dt * outside.at(d, high, p).1 / inertia;
                    let face = grid.face_unchecked(axis, p);
                    let sign = if high { -1. } else { 1. };
                    let inward = (sign * before.velocity[d][face]).max(0.);
                    // Implicit in one of the two factors of the square.
                    let loss = dt * 0.5 * entering * inward / inertia;
                    let loss = inward * loss / (1. + loss);
                    let speed = &mut self.velocity[d][face];
                    *speed = checked(*speed + sign * (push - loss))?;
                }
            }
        }
        Ok(())
    }
}
