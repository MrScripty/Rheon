//! Steps of a flow with water and air.
//!
//! The pressure leaves out the weight of the water below the still level. What
//! remains of gravity acts only where the density changes, in proportion to
//! the height of the surface there. Still water then stays at rest next to any
//! body and across the ends of boxes.
use super::{
    Fields, FlowError, FlowLoad, FlowPose, FlowSettings, FlowSurface, Moved, VoxelFlow,
    body::Body,
    floating::Coupled,
    grid::{End, PAD},
    moving::{Moving, Region, join},
    surface::{Surface, density, loose},
};
use crate::parallel::{for_each_row_of, map_costly};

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
    /// Water in m³ that the motion of bodies has made and that is still to go.
    excess: f64,
}

/// Length of a step, and time by which the water moves in it. The water goes
/// from `behind` the present time to half a step after it, but never further
/// than the limit of a step. If this leaves it behind, short steps follow until
/// it has caught up.
pub(super) fn split(longest: f64, limit: f64, behind: f64) -> [f64; 2] {
    let catching = (2. * (limit - behind)).max(0.5 * limit);
    let dt = longest.min(limit).min(catching);
    [dt, (behind + 0.5 * dt).min(limit)]
}

/// Cells with less water count as air for the length of a step.
const DRY: f64 = 0.01;

/// Rooms of the cells under finer boxes.
fn restrict_rooms(boxes: &mut [Surface], levels: &[Fields]) {
    for l in (1..levels.len()).rev() {
        let (a, b) = boxes.split_at_mut(l);
        let parent = levels[l].patch.parent;
        b[0].restrict_room(&levels[l], &mut a[parent], levels[parent].patch.shape);
    }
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
        restrict_rooms(&mut boxes, levels);
        let ends = levels[0].patch.ends;
        let mut water = Self {
            set,
            air: set.air_density_kg_m3 / settings.density_kg_m3,
            nu: settings.kinematic_viscosity_m2_s,
            boxes,
            light: levels.iter().map(|f| f.light.clone()).collect(),
            closed: !ends.as_flattened().contains(&End::Outlet),
            excess: 0.,
        };
        water.exchange(levels);
        water
    }

    /// Fractions and planes of all boxes.
    pub fn exchange(&mut self, levels: &[Fields]) {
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

    /// Take the densities out of the levels, or put them back.
    pub fn trade(&mut self, levels: &mut [Fields]) {
        for ((f, w), light) in levels.iter_mut().zip(&mut self.boxes).zip(&mut self.light) {
            std::mem::swap(&mut f.give, &mut w.give);
            std::mem::swap(&mut f.light, light);
        }
    }

    /// Sum over the cells of parts of the boxes, without those under finer
    /// boxes, times the volume of a cell in m³.
    fn sum(
        &self,
        levels: &[Fields],
        regions: &[Option<Region>],
        value: impl Fn(&Fields, &Surface, usize) -> f64 + Sync,
    ) -> f64 {
        let mut total = 0.;
        for (l, ((f, w), region)) in levels.iter().zip(&self.boxes).zip(regions).enumerate() {
            let Some([x, y, z]) = region.map(|r| f.patch.within(r)) else {
                continue;
            };
            let finer = levels.iter().skip(l + 1).map(|g| &g.patch);
            let under: Vec<_> = finer.filter(|p| p.parent == l).collect();
            let planes = map_costly((z[1] - z[0]).max(0) as usize, |k| {
                let mut sum = 0.;
                for j in y[0]..y[1] {
                    for i in x[0]..x[1] {
                        let c = [i, j, z[0] + k as isize];
                        if f.patch.own(&under, c) {
                            sum += value(f, w, f.patch.shape.at(c));
                        }
                    }
                }
                sum
            });
            total += planes.into_iter().sum::<f64>() * f.patch.h.powi(3);
        }
        total
    }

    /// Volume of the water in m³.
    fn volume(&self, levels: &[Fields]) -> f64 {
        let all: Vec<_> = levels.iter().map(|f| Some(f.patch.whole())).collect();
        self.sum(levels, &all, |_, w, q| w.room[q] * w.f[q])
    }

    /// Remove the water that the motion of bodies has made. A wall that closes
    /// a cell within a step pushes out more than was left there, and the next
    /// cell lacks it. In deep water both are wet, and nothing is made. Under a
    /// thin film the next one is dry. Partly filled cells near the bodies give
    /// or take the difference.
    fn even_out(&mut self, levels: &[Fields], regions: &[Option<Region>]) {
        let loose = self.sum(levels, regions, |_, w, q| w.room[q] * loose(w.f[q]));
        if loose <= 0. {
            return;
        }
        let part = (self.excess / loose).clamp(-0.5, 0.5);
        for ((f, w), region) in levels.iter().zip(&mut self.boxes).zip(regions) {
            if let Some(region) = region {
                w.even_out(f, f.patch.within(*region), part);
            }
        }
        self.excess -= part * loose;
    }

    /// Follow the bodies to new places, where they moved in a step or not.
    pub fn reopen(&mut self, levels: &[Fields], moved: bool) {
        let boxes = self.boxes.iter().filter(|_| moved);
        let before: Vec<_> = boxes.map(|w| w.room.clone()).collect();
        for (f, w) in levels.iter().zip(&mut self.boxes) {
            w.reopen(f);
        }
        restrict_rooms(&mut self.boxes, levels);
        for ((f, w), before) in levels.iter().zip(&mut self.boxes).zip(&before) {
            w.keep(f, before);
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
        let planes = map_costly(s.n[2], |k| {
            let mut most = 0f64;
            for j in 0..s.n[1] {
                let q = s.cell([0, j, k]);
                for q in q..q + s.n[0] {
                    if w.room[q] <= 0. {
                        continue;
                    }
                    let speeds =
                        (0..3).map(|d| f.flow[d][q].abs().max(f.flow[d][q + s.stride[d]].abs()));
                    // A sliver may have sides much larger than its room. Little
                    // flows there, so it must not shorten all steps.
                    let sides = (0..3).map(|d| f.open[d][q] + f.open[d][q + s.stride[d]]);
                    let room = w.room[q].max(sides.sum::<f64>() / 6.);
                    // Only water could overflow where all three sweeps add to a
                    // cell. Air may cross half a cell along each axis, but no
                    // more than one in total.
                    let (sum, top) = speeds.fold((0., 0f64), |(s, m), v| (s + v, m.max(v)));
                    let sum = if w.f[q] > DRY {
                        sum
                    } else {
                        top.max(0.5 * sum)
                    } / room;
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
        let water = self.water.as_ref();
        water.map_or(0., |water| water.volume(&self.levels))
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

    /// Move the bodies over a step and find the openings at their new places.
    pub(super) fn move_bodies(&mut self, dt: f64, part: f64) {
        self.with_movers(dt, |moving, levels, bodies| {
            moving.advance(levels, bodies, dt, part);
        });
    }

    /// Give the free bodies the speeds that they have without the change of
    /// the pressure in a step.
    fn launch(
        &mut self,
        before: &[FlowPose],
        dt: f64,
        part: f64,
    ) -> Result<Vec<Coupled>, FlowError> {
        let (Some(moving), Some(water)) = (&mut self.moving, &self.water) else {
            return Ok(Vec::new());
        };
        let density = self.settings.density_kg_m3;
        let mut all = Vec::new();
        for (body, before) in before.iter().enumerate() {
            if moving.movers[body].free.is_none() {
                continue;
            }
            let load = &moving.drag[moving.first + body];
            let ([a, b, c], [d, e, f]) = (load.friction_n, load.friction_nm);
            let drag = [a, b, c, d, e, f];
            let mover = &mut moving.movers[body];
            let gravity = water.set.gravity_m_s2;
            let (mut speed, gain) = mover
                .launch(before, drag, gravity, dt, part)
                .ok_or(FlowError::InvalidSettings)?;
            let coupled = Coupled {
                body,
                grips: moving.grips(&self.levels, body),
                gain: gain.map(|row| row.map(|v| v * density)),
            };
            let push = coupled.gather_by(|l, q| water.pressure(l, &self.levels[l], q));
            coupled.slow(&mut speed, push, dt);
            moving.movers[body].settle(speed);
            all.push(coupled);
        }
        if !all.is_empty() {
            moving.follow(&mut self.levels);
        }
        Ok(all)
    }

    /// Give the free bodies their speeds at the end of a step.
    fn land(&mut self, coupled: &mut [Coupled]) {
        let Some(moving) = self.moving.as_mut().filter(|_| !coupled.is_empty()) else {
            return;
        };
        for c in coupled {
            let push = c.gather(&self.change);
            let mover = &mut moving.movers[c.body];
            if let Some(mut speed) = mover.free.as_ref().map(|free| free.speed) {
                c.slow(&mut speed, push, 1.);
                mover.settle(speed);
            }
        }
        moving.follow(&mut self.levels);
    }

    /// Change the openings, also those that the water uses. In a step of `dt` the
    /// bodies have moved.
    pub(super) fn with_movers(
        &mut self,
        dt: f64,
        change: impl FnOnce(&mut Moving, &mut [Fields], &[Body]),
    ) {
        let Some(moving) = &mut self.moving else {
            return;
        };
        let (moved, old) = (dt > 0., moving.regions().to_vec());
        if let Some(water) = &mut self.water {
            if moved {
                let given = water.sum(&self.levels, &old, |f, w, q| w.given(f, q));
                water.excess += dt * given - water.volume(&self.levels);
            }
            water.trade(&mut self.levels);
        }
        change(moving, &mut self.levels, &self.bodies);
        if let Some(water) = &mut self.water {
            water.trade(&mut self.levels);
            water.reopen(&self.levels, moved);
            if moved {
                water.excess += water.volume(&self.levels);
                let both = old.iter().zip(moving.regions());
                let both: Vec<_> = both.map(|(a, b)| join(*a, *b)).collect();
                water.even_out(&self.levels, &both);
            }
            water.exchange(&self.levels);
        }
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
                let density = |f: f64| density(f, water.air);
                let outside = density(outer.f[j.outer]);
                let changes = j.seen(|q| density(w.f[q])).map(|v| outside - v);
                let weight = if changes == [0.; 4] {
                    0.
                } else {
                    w.joint_weight(f, outer, parent, &water.set, j)
                };
                let inside = j.seen(|q| f.p[q]);
                for (k, q) in j.faces.into_iter().enumerate() {
                    let pressure = parent.p[j.outer] - inside[k];
                    let pull = j.inward * (pressure + changes[k] * weight) / 1.5;
                    f.u[j.axis][q] += scale * f.give[j.axis][q] * pull;
                }
            }
        }
    }

    /// Set the speeds of a parent next to its boxes to those that arrive in the
    /// middle of its cells. A jet from a small opening widens there, and the
    /// rest of the side moves with the body. Without this, air that escapes
    /// beside a deck would drag the water on it along, by its momentum and by
    /// the eddies. The next exchange brings back the speeds in the openings.
    /// [Fields::flow] never changes here.
    pub(super) fn widen(&mut self) {
        for l in 1..self.levels.len() {
            let (a, b) = self.levels.split_at_mut(l);
            let parent = &mut a[b[0].patch.parent];
            let stride = parent.patch.shape.stride;
            for j in &b[0].joints {
                let d = j.axis;
                let [low, high] = [j.outer, j.outer + stride[d]];
                let (side, far) = if j.inward > 0. {
                    (high, low)
                } else {
                    (low, high)
                };
                let [open, wide] = [side, far].map(|q| parent.open[d][q]);
                if open < wide {
                    let body = parent.carry[d].get(side).map_or(0., |v| v / (1. - open));
                    let u = &mut parent.u[d][side];
                    *u = body + (*u - body) * open / wide;
                }
            }
        }
    }

    /// Advance the water from half a step before the present time to half a step
    /// after it, and then the speeds. This keeps the energy of waves, also when
    /// the length of the steps changes.
    pub(super) fn step_surface(&mut self, longest: f64) -> Result<Moved, FlowError> {
        let set = self.settings;
        let Some(mut water) = self.water.take() else {
            return Err(FlowError::InvalidSettings);
        };
        self.widen();
        let mut fastest = 0f64;
        for (l, f) in self.levels.iter_mut().enumerate() {
            water.viscosity(l, f, set.eddy_constant);
            fastest = fastest.max(water.rate(l, f));
        }
        // The sweeps need half of the step of the other solver.
        let mut limit = 0.5 * set.courant / fastest;
        if let Some(moving) = &self.moving {
            limit = limit.min(moving.longest(&self.levels));
        }
        let [dt, moved] = split(longest, limit, self.behind);
        if dt.is_nan() || dt <= 0. {
            return Err(FlowError::Unstable);
        }
        self.behind += dt - moved;
        if let Some(sea) = &self.sea {
            for (f, w) in self.levels.iter().zip(&mut water.boxes) {
                sea.raise(f, w, self.time + 0.5 * dt);
            }
        }
        let mut friction = Vec::new();
        let mut drag = vec![FlowLoad::default(); self.loads.len()];
        for (l, (f, body)) in self.levels.iter_mut().zip(&self.bodies).enumerate() {
            let find =
                |body: &Body, f: &Fields| body.friction(f, |q| water.fluid(water.fraction(l, q)));
            let force = find(body, f);
            let moving = self.moving.as_ref().map(|m| &m.bodies[l]);
            let moving = moving.map(|body| (body, find(body, f)));
            water.boxes[l].rub(f, dt);
            body.slow(f, &force, dt);
            friction.push(force);
            if let Some((body, force)) = moving {
                body.slow(f, &force, dt);
                body.add_drag(&force, set.density_kg_m3, &mut drag);
            }
            water.boxes[l].start();
        }
        if let Some(moving) = &mut self.moving {
            moving.drag = drag;
        }
        self.exchange_speeds();
        // The water moves up and down first. A stream then carries what it gained
        // by that, as it will carry the push of gravity that follows from it.
        // Another order would let waves grow or fade in a stream. To alternate
        // between X and Y removes the preference of one of them.
        self.odd = !self.odd;
        let order = if self.odd { [2, 0, 1] } else { [2, 1, 0] };
        for e in order {
            for (f, w) in self.levels.iter().zip(&mut water.boxes) {
                w.flow(f, e, moved);
            }
            for l in (1..self.levels.len()).rev() {
                let (a, b) = water.boxes.split_at_mut(l);
                let parent = self.levels[l].patch.parent;
                let outer = self.levels[parent].patch.shape;
                b[0].restrict_wet(&self.levels[l], e, &mut a[parent], outer);
            }
            for (f, w) in self.levels.iter().zip(&mut water.boxes) {
                w.sweep(f, e, moved);
            }
            water.exchange(&self.levels);
            self.widen();
            let boxes = self.levels.iter_mut().zip(&mut water.boxes);
            for ((f, w), light) in boxes.zip(&water.light) {
                w.carry(f, light, e, water.air, moved);
            }
            self.exchange_speeds();
        }
        let closed = water.closed;
        self.water = Some(water);
        let poses = self.moving.as_ref().map(|m| m.poses().to_vec());
        self.move_bodies(moved, dt / longest);
        let mut coupled = self.launch(&poses.unwrap_or_default(), dt, dt / longest)?;
        self.load_water();
        if let (Some(sea), Some(water)) = (&mut self.sea, &self.water) {
            sea.now = self.time + dt;
            for (f, w) in self.levels.iter_mut().zip(&water.boxes) {
                sea.ease(f, &w.f, dt);
            }
        }
        self.push_water(dt);
        self.exchange();
        let iterations = self.project(set.tolerance, &coupled)?;
        self.land(&mut coupled);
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
