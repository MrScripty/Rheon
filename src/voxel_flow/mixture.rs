//! Steps of a flow with water and air.
//!
//! The pressure leaves out the weight of the water below the still level. What
//! remains of gravity acts only where the density changes, in proportion to
//! the height of the surface there. Still water then stays at rest next to any
//! body and across the ends of boxes.
use super::{
    Fields, FlowError, FlowSettings, FlowSurface, Moved, VoxelFlow,
    grid::{End, PAD},
    surface::{Surface, density},
};
use crate::parallel::for_each_row_of;

pub(super) struct Water {
    pub set: FlowSurface,
    /// Density of the air in parts of that of the water.
    pub air: f64,
    /// Kinematic viscosity of the water.
    nu: f64,
    pub boxes: Vec<Surface>,
    /// [Fields::light] for the density of water.
    pub light: Vec<[Vec<f64>; 3]>,
    /// Whether all ends of the tank are walls.
    pub closed: bool,
}

impl Water {
    pub fn new(set: FlowSurface, settings: &FlowSettings, levels: &[Fields]) -> Self {
        let mut boxes: Vec<_> = levels
            .iter()
            .enumerate()
            .map(|(l, f)| {
                let parent = (l > 0).then(|| levels[f.patch.parent].patch.shape);
                Surface::new(f, parent, &set)
            })
            .collect();
        for l in (1..levels.len()).rev() {
            let (a, b) = boxes.split_at_mut(l);
            let parent = levels[l].patch.parent;
            b[0].restrict_room(&levels[l], &mut a[parent], levels[parent].patch.shape);
        }
        let ends = levels[0].patch.ends;
        let mut water = Self {
            set,
            air: set.air_density_kg_m3 / settings.density_kg_m3,
            nu: settings.kinematic_viscosity_m2_s,
            boxes,
            light: levels.iter().map(|f| f.light.clone()).collect(),
            closed: !ends.as_flattened().contains(&End::Outlet),
        };
        water.exchange(levels);
        water
    }

    /// Fractions and planes of all boxes.
    fn exchange(&mut self, levels: &[Fields]) {
        for l in (1..levels.len()).rev() {
            let (a, b) = self.boxes.split_at_mut(l);
            let parent = levels[l].patch.parent;
            b[0].restrict(&levels[l], &mut a[parent], levels[parent].patch.shape);
        }
        for (l, f) in levels.iter().enumerate() {
            let (a, b) = self.boxes.split_at_mut(l);
            let parent = a.get(f.patch.parent);
            b[0].complete(f, parent);
        }
    }

    /// Pressure over the density of water in a cell of a box.
    pub fn pressure(&self, l: usize, f: &Fields, q: usize) -> f64 {
        self.boxes[l].whole_pressure(f, &self.set, self.air, q)
    }

    /// Fraction of water in a cell of a box.
    pub fn fraction(&self, l: usize, q: usize) -> f64 {
        self.boxes[l].f[q].clamp(0., 1.)
    }

    /// Kinematic viscosity and density at a fraction of water.
    fn fluid(&self, f: f64) -> [f64; 2] {
        if f > 0.5 {
            [self.nu, 1.]
        } else {
            [self.set.air_viscosity_m2_s, self.air]
        }
    }

    /// Viscosity times density of each cell.
    fn viscosity(&self, l: usize, f: &mut Fields, eddy_constant: f64) {
        let s = f.patch.shape;
        f.viscosity(0., eddy_constant);
        let (water, air) = (self.nu, self.set.air_viscosity_m2_s * self.air);
        let fraction = &self.boxes[l].f;
        let (pad, n) = (PAD, s.n);
        for_each_row_of(&mut f.nu, s.plane(), |k, plane| {
            let at = k * s.plane();
            for (i, (nu, &part)) in plane.iter_mut().zip(&fraction[at..]).enumerate() {
                // Cells around the box have no eddies.
                let c = [i % s.m[0], i / s.m[0], k];
                if !(0..3).all(|d| (pad..pad + n[d]).contains(&c[d])) {
                    *nu = 0.;
                }
                let part = part.clamp(0., 1.);
                let own = if water > 0. && air > 0. {
                    1. / (part / water + (1. - part) / air)
                } else {
                    part * water + (1. - part) * air
                };
                *nu = *nu * density(part, self.air) + own;
            }
        });
    }

    /// Steps per time that the speeds, the viscosity and waves allow.
    fn rate(&self, l: usize, f: &Fields) -> f64 {
        let (s, h, w) = (f.patch.shape, f.patch.h, &self.boxes[l]);
        let planes = crate::parallel::map_costly(s.n[2], |k| {
            let mut most = 0f64;
            for j in 0..s.n[1] {
                let q = s.cell([0, j, k]);
                for q in q..q + s.n[0] {
                    if w.room[q] <= 0. {
                        continue;
                    }
                    let speeds =
                        (0..3).map(|d| f.flow[d][q].abs().max(f.flow[d][q + s.stride[d]].abs()));
                    let sum = speeds.sum::<f64>() / w.room[q];
                    let pull = 6. * f.nu[q] / (h * density(w.f[q], self.air));
                    // A speed that is not a number must not get lost.
                    let rate = sum + pull;
                    most = if rate.is_nan() {
                        f64::INFINITY
                    } else {
                        most.max(rate)
                    };
                }
            }
            most
        });
        let own = planes.into_iter().fold(0., f64::max) / h;
        0.5 * (own + (own * own + 4. * self.set.gravity_m_s2 / h).sqrt())
    }
}

impl VoxelFlow {
    /// Put water where a rule on the place in m says so, and everything at
    /// rest. Needs [FlowSettings::surface].
    pub fn fill(&mut self, wet: impl Fn([f64; 3]) -> bool + Sync) -> Result<(), FlowError> {
        let Some(water) = &mut self.water else {
            return Err(FlowError::InvalidSettings);
        };
        for (f, surface) in self.levels.iter().zip(&mut water.boxes) {
            surface.fill(f, &wet);
        }
        water.exchange(&self.levels);
        self.load_water();
        for f in &mut self.levels {
            f.p.fill(0.);
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn surfaces(&self) -> &[Surface] {
        self.water.as_ref().map_or(&[], |water| &water.boxes)
    }

    /// Volume of the water in m³.
    pub fn water_m3(&self) -> f64 {
        let Some(water) = &self.water else {
            return 0.;
        };
        let covered = |l: usize, c: [usize; 3]| {
            self.levels.iter().skip(l + 1).any(|f| {
                let p = &f.patch;
                p.parent == l && (0..3).all(|d| (p.low[d]..p.high[d]).contains(&c[d]))
            })
        };
        let each = self.levels.iter().zip(&water.boxes).enumerate();
        each.map(|(l, (f, w))| {
            let s = f.patch.shape;
            let mut sum = 0.;
            for k in 0..s.n[2] {
                for j in 0..s.n[1] {
                    for i in 0..s.n[0] {
                        if !covered(l, [i, j, k]) {
                            let q = s.cell([i, j, k]);
                            sum += w.room[q] * w.f[q];
                        }
                    }
                }
            }
            sum * f.patch.h.powi(3)
        })
        .sum()
    }

    /// Part of water in the smallest cell that holds a point, or nothing
    /// outside of the tank.
    pub fn water_at(&self, point_m: [f64; 3]) -> Option<f64> {
        let water = self.water.as_ref()?;
        self.levels.iter().enumerate().rev().find_map(|(l, f)| {
            let at = |d: usize| (point_m[d] - f.patch.origin[d]) / f.patch.h;
            let p: [f64; 3] = std::array::from_fn(at);
            let inside = (0..3).all(|d| p[d] >= 0. && p[d] < f.patch.shape.n[d] as f64);
            inside.then(|| water.fraction(l, f.patch.shape.cell(p.map(|p| p as usize))))
        })
    }

    /// Let the densities of the present water act on the pressure.
    pub(super) fn load_water(&mut self) {
        let Some(water) = &mut self.water else {
            return;
        };
        for (l, f) in self.levels.iter_mut().enumerate() {
            water.boxes[l].load(f, water.air);
            water.boxes[l].weigh(f, &water.set, water.air);
            for (d, light) in f.light.iter_mut().enumerate() {
                let (s, t) = (f.patch.shape, f.patch.shape.stride[d]);
                let (full, part) = (&water.light[l][d], &water.boxes[l].f);
                for_each_row_of(light, s.plane(), |k, plane| {
                    for (i, v) in plane.iter_mut().enumerate() {
                        let q = k * s.plane() + i;
                        if full[q] > 0. && q >= t {
                            let sum = density(part[q - t], water.air) + density(part[q], water.air);
                            *v = 2. * full[q] / sum;
                        }
                    }
                });
            }
        }
        for l in 1..self.levels.len() {
            let parent = self.levels[self.levels[l].patch.parent].patch.shape;
            self.levels[l].join(parent);
        }
        self.poisson.refresh(&self.levels);
    }

    /// Change the speeds by the pressure of the last step and the weight of
    /// the water.
    fn push_water(&mut self, dt: f64) {
        let Some(water) = &self.water else {
            return;
        };
        for l in (0..self.levels.len()).rev() {
            let (a, b) = self.levels.split_at_mut(l);
            let (f, w) = (&mut b[0], &water.boxes[l]);
            let scale = dt / f.patch.h;
            f.push_loaded(&w.jump, scale);
            let Some(parent) = a.get(f.patch.parent) else {
                continue;
            };
            let outer = &water.boxes[f.patch.parent];
            for j in &f.joints {
                let sum = |v: &dyn Fn(usize) -> f64| -> f64 {
                    (0..4).map(|k| j.share[k] * v(j.cells[k])).sum()
                };
                let inside = sum(&|q| density(w.f[q], water.air));
                let change = density(outer.f[j.outer], water.air) - inside;
                let weight = if change == 0. {
                    0.
                } else {
                    w.joint_weight(f, outer, parent, &water.set, j)
                };
                let pressure = parent.p[j.outer] - sum(&|q| f.p[q]);
                let pull = j.inward * (pressure + change * weight) / 1.5;
                for q in j.faces {
                    f.u[j.axis][q] += scale * f.give[j.axis][q] * pull;
                }
            }
        }
    }

    /// Advance the water, which is half a step ahead of the speeds, and then
    /// the speeds. This keeps the energy of waves.
    pub(super) fn step_surface(&mut self, longest: f64) -> Result<Moved, FlowError> {
        let set = self.settings;
        let Some(mut water) = self.water.take() else {
            return Err(FlowError::InvalidSettings);
        };
        let mut fastest = 0f64;
        for (l, f) in self.levels.iter_mut().enumerate() {
            water.viscosity(l, f, set.eddy_constant);
            fastest = fastest.max(water.rate(l, f));
        }
        // The sweeps need half of the step of the other solver.
        let dt = longest.min(0.5 * set.courant / fastest);
        if dt.is_nan() || dt <= 0. {
            return Err(FlowError::Unstable);
        }
        let mut friction = Vec::new();
        for (l, (f, body)) in self.levels.iter_mut().zip(&self.bodies).enumerate() {
            let force = body.friction(f, |q| water.fluid(water.fraction(l, q)));
            water.boxes[l].rub(f, dt);
            body.slow(f, &force, dt);
            friction.push(force);
            water.boxes[l].start();
        }
        self.exchange_speeds();
        // Another order in every other step removes the preference of an axis.
        self.odd = !self.odd;
        for e in if self.odd { [0, 1, 2] } else { [2, 1, 0] } {
            for (f, w) in self.levels.iter().zip(&mut water.boxes) {
                w.flow(f, e, dt);
            }
            for l in (1..self.levels.len()).rev() {
                let (a, b) = water.boxes.split_at_mut(l);
                let parent = self.levels[l].patch.parent;
                let outer = self.levels[parent].patch.shape;
                b[0].restrict_wet(&self.levels[l], e, &mut a[parent], outer);
            }
            for (f, w) in self.levels.iter().zip(&mut water.boxes) {
                w.sweep(f, e, dt);
            }
            water.exchange(&self.levels);
            for (f, w) in self.levels.iter_mut().zip(&mut water.boxes) {
                w.carry(f, e, water.air, dt);
            }
            self.exchange_speeds();
        }
        let closed = water.closed;
        self.water = Some(water);
        self.load_water();
        self.push_water(dt);
        self.exchange();
        let iterations = self.project(set.tolerance)?;
        for (f, change) in self.levels.iter_mut().zip(&self.change) {
            for (p, change) in f.p.iter_mut().zip(change) {
                *p += change / dt;
            }
        }
        if closed {
            // Only differences count, so keep the last corner at zero.
            let s = self.levels[0].patch.shape;
            let base = self.levels[0].p[s.cell(s.n.map(|n| n - 1))];
            for f in &mut self.levels {
                for p in &mut f.p {
                    *p -= base;
                }
            }
        }
        for l in (1..self.levels.len()).rev() {
            let (a, b) = self.levels.split_at_mut(l);
            b[0].restrict_pressure(&mut a[b[0].patch.parent]);
        }
        Ok((
            dt,
            [iterations, 0, 0],
            self.poisson.largest_rest(),
            friction,
        ))
    }
}
