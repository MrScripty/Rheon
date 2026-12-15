//! Replace the advection of staggered dual volumes incident to a 2:1
//! interface. Only the exterior coarse cells and the fine cells count.
//! Each transfer uses the same stage source on both sides. We correct
//! the stage destination before the next stage, viscosity or pressure.
use super::{
    Axis, COURANT_LIMIT, CenteredSamples, CompositeImpulse, MomentumStage,
    VoxelMaterialError as Error, checked, divide, face_mass, impulse::stage_interval,
    momentum_product, multiply, stages::Update,
};
use crate::voxel_material::WallBlock;

mod cycle;
mod trace;
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::voxel_material) enum InterfaceAdvection {
    #[default]
    Standard,
    Affine,
    Skew,
    Cycle,
}

type Point = [usize; 3];

#[derive(Clone, Copy)]
struct Face(Axis, Point);

#[derive(Clone, Copy)]
struct Side(Axis, bool);

impl Side {
    fn sign(self) -> f64 {
        if self.1 { 1. } else { -1. }
    }

    fn opposite(self) -> Self {
        Self(self.0, !self.1)
    }
}

// Both terms use outward signs relative to the dual volume being updated.
// Sum the positive rates before cancellation, including in counterflow.
#[derive(Default)]
struct Rates {
    momentum: f64,
    outgoing: f64,
}

impl Rates {
    fn add(&mut self, mass: f64, speed: f64) -> Result<(), Error> {
        self.outgoing = checked(self.outgoing + mass.max(0.))?;
        self.momentum = checked(self.momentum + momentum_product(mass, speed)?)?;
        Ok(())
    }
}

impl Update<'_> {
    fn source(&self, axis: Axis) -> &[f64] {
        use MomentumStage::*;
        let v = match self.stage {
            Donor => self
                .fluxes
                .local_donors
                .map_or(&self.state.velocity, |(v, _)| v),
            LimitedFinal(v) | CenteredSecond(v) | CenteredFinal(v) => v,
            _ => &self.state.velocity,
        };
        &v[axis.index()]
    }

    fn index(&self, Face(a, p): Face) -> usize {
        self.state.grid.face_unchecked(a, p)
    }

    fn speed(&self, face: Face) -> f64 {
        self.source(face.0)[self.index(face)]
    }

    fn mass(&self, Face(a, p): Face) -> Result<f64, Error> {
        face_mass(self.state, self.fraction, a, p)
    }

    fn primal(&self, axis: Axis, p: Point) -> f64 {
        self.fluxes.j[axis.index()][self.state.grid.face_unchecked(axis, p)]
    }

    fn dual(&self, Face(a, p): Face, Side(b, high): Side) -> Result<f64, Error> {
        self.fluxes.dual_flux(self.state.periodic, a, p, b, high)
    }

    fn trace(&self, Face(a, p): Face, Side(b, high): Side, rate: f64) -> Result<f64, Error> {
        if rate == 0. {
            return Ok(0.);
        }
        self.fluxes.face_speed(
            self.state,
            a,
            p,
            (b, high, rate),
            self.stage,
            CenteredSamples {
                velocity: self.source(a),
                new_fraction: Some(self.fraction),
                old_mass: face_mass(self.state, self.state.liquid_fraction(), a, p)?,
                new_mass: face_mass(self.state, self.fraction, a, p)?,
            },
        )
    }

    fn correct(&mut self, face: Face, impulse: f64, mass: f64) -> Result<(), Error> {
        let i = self.index(face);
        let v = &mut self.out[face.0.index()][i];
        *v = checked(*v + divide(impulse, mass)?)?;
        Ok(())
    }

    fn check_courant(&mut self, dt: f64, outgoing: f64, mass: f64) -> Result<(), Error> {
        let actual = divide(multiply(dt, outgoing)?, mass)?;
        if actual > COURANT_LIMIT {
            return Err(Error::Courant {
                actual,
                limit: COURANT_LIMIT,
            });
        }
        self.report.mass_courant = self.report.mass_courant.max(actual);
        Ok(())
    }

    // Replace one coarse dual rate with the paired rates, or split all
    // fine artificial boundary rates into their constituent half tiles.
    fn outgoing(&self, face: Face, replace: Option<(Side, f64)>) -> Result<f64, Error> {
        let Face(a, p) = face;
        let mut total = 0.;
        for b in Axis::ALL {
            let d = b.index();
            for upper in [false, true] {
                let side = Side(b, upper);
                if let Some((Side(n, high), out)) = replace
                    && n == b
                    && high == upper
                {
                    total += out;
                } else if a != b
                    && self.state.interface_phase[d].is_some()
                    && at_end(p[d], self.state.grid.counts()[d], upper)
                {
                    let mut tile = p;
                    tile[d] += usize::from(upper);
                    for q in self.tiles(a, tile).into_iter().flatten() {
                        total += 0.5 * (side.sign() * self.primal(b, q)).max(0.);
                    }
                } else {
                    total += (side.sign() * self.dual(face, side)?).max(0.);
                }
            }
        }
        checked(total)
    }

    // The two primal tiles bracketing a tangential component. An open
    // physical endpoint owns only its interior half. A periodic endpoint
    // wraps to the opposite tile and is updated once.
    fn tiles(&self, tangent: Axis, mut p: Point) -> [Option<Point>; 2] {
        let a = tangent.index();
        let n = self.state.grid.counts()[a];
        let right = (p[a] < n).then_some(p);
        let left = if p[a] > 0 || self.state.periodic.0[a] {
            p[a] = self.state.periodic.previous(a, p[a], n);
            Some(p)
        } else {
            None
        };
        [right, left]
    }
}

fn at_end(i: usize, size: usize, high: bool) -> bool {
    if high { i + 1 == size } else { i == 0 }
}

struct Pair<'a, 'b, 'c> {
    coarse: Update<'a>,
    fine: Update<'b>,
    block: WallBlock,
    trace: InterfaceAdvection,
    dt: f64,
    stage_dt: f64,
    audit: Option<&'c mut CompositeImpulse>,
    interval: f64,
}

impl Pair<'_, '_, '_> {
    // Split each fine primal tile into halves, matching its low and high
    // tangential endpoints to the corresponding endpoints on the parent.
    // Each parent endpoint receives half the total rate, even on a slope.
    // Without an upstream stencil, the limited scheme falls back to donor.
    fn shared_speed(&self, outer: Face, inner: Face, outward: f64) -> f64 {
        let u = self.coarse.speed(outer);
        let v = self.fine.speed(inner);
        match self.coarse.stage {
            MomentumStage::Donor | MomentumStage::LimitedFirst | MomentumStage::LimitedFinal(_) => {
                if outward > 0. {
                    v
                } else {
                    u
                }
            }
            _ => 0.5 * u + 0.5 * v,
        }
    }

    // Tangential coarse face in the first exterior layer. Its original
    // crossing is replaced once, and the opposite impulses go to the fine
    // endpoints. At a box edge a prescribed fine endpoint belongs to a
    // shared normal face, updated separately in normal().
    fn tangent(&mut self, side: Side, a: Axis, plane: Point) -> Result<(), Error> {
        let Side(b, high) = side;
        let d = b.index();
        let t = a.index();
        let low = self.block.lower();
        let mut p = plane;
        p[d] -= usize::from(!high);
        let outer = Face(a, p);
        let active = self.coarse.state.face_active(a, p);
        let mut rates = Rates::default();
        let counts = self.fine.state.grid.counts();
        for (end, tile) in self.coarse.tiles(a, plane).into_iter().enumerate() {
            let Some(tile) = tile else { continue };
            if !(low[t]..self.block.upper()[t]).contains(&tile[t]) {
                // This half still joins two coarse unknowns at a box edge.
                let rate = 0.5 * self.coarse.primal(b, tile);
                let speed = self.coarse.trace(outer, side.opposite(), rate)?;
                rates.add(-side.sign() * rate, speed)?;
                continue;
            }
            for q in self.block.children(b, tile) {
                let rate = 0.5 * side.sign() * self.fine.primal(b, q);
                if rate == 0. {
                    continue;
                }
                let mut r = q;
                r[d] -= usize::from(high);
                r[t] = self
                    .fine
                    .state
                    .periodic
                    .canonical_face(t, r[t] + end, counts[t]);
                let inner = Face(a, r);
                let shared = match self.trace {
                    InterfaceAdvection::Standard => self.shared_speed(outer, inner, rate),
                    InterfaceAdvection::Affine => self.affine_speed(b, outer, inner)?,
                    InterfaceAdvection::Skew | InterfaceAdvection::Cycle => {
                        self.skew_speed(side, outer, inner, rate)?
                    }
                };
                rates.add(-rate, shared)?;
                if !self.fine.state.face_active(a, r) {
                    continue;
                }
                // The missing-neighbour trace in every native fine stage
                // is the accepted tangential speed, including on inflow.
                let old = self.fine.state.velocity(a)[self.fine.index(inner)];
                let mass = self.fine.mass(inner)?;
                let diff = momentum_product(rate, checked(old - shared)?)?;
                if let Some(audit) = self.audit.as_deref_mut() {
                    let transfer = momentum_product(self.interval, diff)?;
                    audit.exchange(t, transfer, transfer)?;
                    if !active {
                        // Along a physical inlet or wall a coarse endpoint
                        // also overlaps the first free fine sample. Only
                        // that sample receives this half-tile transfer.
                        let incoming = momentum_product(-rate, shared)?;
                        audit.constrained_end(t, momentum_product(self.interval, incoming)?)?;
                    }
                }
                self.fine
                    .correct(inner, momentum_product(self.stage_dt, diff)?, mass)?;
                let out = self.fine.outgoing(inner, None)?;
                self.fine.check_courant(self.dt, out, mass)?;
            }
        }
        if active {
            let inside = side.opposite();
            let old_rate = self.coarse.dual(outer, inside)?;
            let old = momentum_product(
                inside.sign() * old_rate,
                self.coarse.trace(outer, inside, old_rate)?,
            )?;
            let mass = self.coarse.mass(outer)?;
            let change = checked(old - rates.momentum)?;
            if let Some(audit) = self.audit.as_deref_mut() {
                audit.exchange(t, momentum_product(self.interval, change)?, 0.)?;
            }
            let impulse = momentum_product(self.stage_dt, change)?;
            self.coarse.correct(outer, impulse, mass)?;
            let out = self
                .coarse
                .outgoing(outer, Some((inside, rates.outgoing)))?;
            self.coarse.check_courant(self.dt, out, mass)?;
        }
        Ok(())
    }

    // A normal component is shared by an exterior coarse half-cell and
    // four interior fine half-cells. Their combined mass is 3/4 of the
    // full coarse dual mass. Replace only its advection acceleration.
    fn normal(&mut self, side: Side, p: Point, children: [Point; 4]) -> Result<(), Error> {
        let Side(a, high) = side;
        let t = a.index();
        let face = Face(a, p);
        let mut old = Rates::default();
        let mut new = Rates::default();
        let mut outer_end = Rates::default();
        let mut inner_end = Rates::default();
        for b in Axis::ALL {
            let d = b.index();
            for upper in [false, true] {
                let edge = Side(b, upper);
                let native = self.coarse.dual(face, edge)?;
                let speed = self.coarse.trace(face, edge, native)?;
                old.add(edge.sign() * native, speed)?;
                if a == b {
                    if high == upper {
                        new.add(edge.sign() * native, speed)?;
                        // The adjacent coarse velocity may itself be an
                        // imposed inlet or wall when only one layer remains.
                        if self.audit.is_some()
                            && let Some(q) = self.coarse.fluxes.momentum_neighbor(
                                self.coarse.state,
                                a,
                                p,
                                a,
                                upper,
                            )
                            && !self.coarse.state.face_active(a, q)
                        {
                            outer_end.add(edge.sign() * native, speed)?;
                        }
                    } else {
                        // Match the four active fine faces one fine cell
                        // inward, using their own outgoing traces.
                        for mut q in children {
                            q[t] = if high { q[t] - 1 } else { 1 };
                            let inner = Face(a, q);
                            let rate = self.fine.dual(inner, side)?;
                            new.add(edge.sign() * rate, self.fine.trace(inner, side, rate)?)?;
                        }
                    }
                    continue;
                }
                let mut outside = p;
                outside[t] -= usize::from(!high);
                outside[d] += usize::from(upper);
                let rate = 0.5 * self.coarse.primal(b, outside);
                let speed = self.coarse.trace(face, edge, rate)?;
                new.add(edge.sign() * rate, speed)?;
                let physical = self.audit.is_some()
                    && !self.coarse.state.periodic.0[d]
                    && at_end(p[d], self.coarse.state.grid.counts()[d], upper);
                if physical {
                    outer_end.add(edge.sign() * rate, speed)?;
                }

                // Only the two fine subfaces on this perimeter contribute.
                // Interior transfers between subfaces of this same tile cancel.
                for q in children {
                    if q[d] % 2 != usize::from(upper) {
                        continue;
                    }
                    let mut inside = q;
                    inside[t] -= usize::from(high);
                    inside[d] += usize::from(upper);
                    let rate = 0.5 * self.fine.primal(b, inside);
                    if rate == 0. {
                        continue;
                    }
                    let speed = if self.fine.state.interface_phase[d].is_some()
                        && at_end(q[d], self.fine.state.grid.counts()[d], upper)
                    {
                        let mut other = p;
                        other[d] = if upper { p[d] + 1 } else { p[d] - 1 };
                        self.shared_speed(Face(a, other), Face(a, q), edge.sign() * rate)
                    } else {
                        self.fine.trace(Face(a, q), edge, rate)?
                    };
                    new.add(edge.sign() * rate, speed)?;
                    if physical {
                        inner_end.add(edge.sign() * rate, speed)?;
                    }
                }
            }
        }
        let mass = multiply(0.75, self.coarse.mass(face)?)?;
        self.coarse.check_courant(self.dt, new.outgoing, mass)?;
        if let Some(audit) = self.audit.as_deref_mut() {
            // The native normal row was excluded on both grids. The four
            // fine half-cells receive 1/3 of this combined row's impulse.
            // Attribute physical perimeter fluxes directly to their own
            // half-cells before computing the artificial exchange.
            let physical = checked(outer_end.momentum + inner_end.momentum)?;
            let total = checked(physical - new.momentum)?;
            let fine = checked(inner_end.momentum - new.momentum / 3.)?;
            audit.exterior[t] =
                checked(audit.exterior[t] - momentum_product(self.interval, physical)?)?;
            audit.exchange(
                t,
                momentum_product(self.interval, total)?,
                momentum_product(self.interval, fine)?,
            )?;
        }
        let replacement = checked(0.75 * old.momentum - new.momentum)?;
        self.coarse
            .correct(face, momentum_product(self.stage_dt, replacement)?, mass)
    }

    fn tile(&mut self, a: Axis, p: Point, children: [Point; 4]) -> Result<(), Error> {
        let high = p[a.index()] == self.block.upper()[a.index()];
        let side = Side(a, high);
        self.normal(side, p, children)?;
        for b in Axis::ALL {
            if a == b {
                continue;
            }
            let t = b.index();
            self.tangent(side, b, p)?;
            // Include the final endpoint unless it aliases the first.
            if p[t] + 1 == self.block.upper()[t] && !self.fine.state.periodic.0[t] {
                let mut end = p;
                end[t] += 1;
                self.tangent(side, b, end)?;
            }
        }
        // Each subface keeps its old deviation from the mean. Projection
        // later imposes the final, flux-closed velocities independently.
        let i = self.coarse.index(Face(a, p));
        let d = a.index();
        let change = checked(self.coarse.out[d][i] - self.coarse.state.velocity[d][i])?;
        for q in children {
            let j = self.fine.index(Face(a, q));
            self.fine.out[d][j] = checked(self.fine.state.velocity[d][j] + change)?;
        }
        Ok(())
    }
}

pub(super) fn couple(
    coarse: Update<'_>,
    fine: Update<'_>,
    block: WallBlock,
    trace: InterfaceAdvection,
    dt: f64,
    cancel: &mut impl FnMut() -> bool,
    audit: Option<&mut CompositeImpulse>,
) -> Result<(), Error> {
    use MomentumStage::*;
    let weight = match coarse.stage {
        Donor | CenteredFirst | LimitedFirst => 1.,
        LimitedFinal(_) => 0.5,
        CenteredSecond(_) => 0.25,
        CenteredFinal(_) => 2. / 3.,
    };
    let mut pair = Pair {
        interval: stage_interval(coarse.stage, dt),
        audit,
        coarse,
        fine,
        block,
        trace,
        dt,
        stage_dt: multiply(dt, weight)?,
    };
    let mut count = 0usize;
    block.visit(|axis, p, children| {
        if count.is_multiple_of(256) && cancel() {
            return Err(Error::Cancelled);
        }
        count += 1;
        pair.tile(axis, p, children)
    })?;
    if trace == InterfaceAdvection::Cycle {
        pair.coarse_cycles(cancel)?;
    }
    for a in Axis::ALL {
        for update in [&mut pair.coarse, &mut pair.fine] {
            update
                .state
                .periodic
                .copy_seam(&update.state.grid, a, &mut update.out[a.index()]);
        }
    }
    Ok(())
}
