//! Transport the staggered momentum with the same primal mass transfers
//! that changed the contents of the two adjoining half cells.
use super::rows::{LANES, Regular, Row};
use super::{
    Axis, Device, Error, MovingTransportReport, State, Sweep, TransportWorkspace, checked, roundoff,
};
use crate::voxel_material::moving::fragments::Budget;
use crate::voxel_material::moving_share;
use crate::voxel_material::ordered::{fold, in_blocks, in_order, in_rows};
use crate::voxel_material::pressure::coupling::column;
use crate::voxel_material::regular::Run;
use crate::voxel_material::transport::{MomentumFluxes, adjacent_cell, face_side};

type Point = [usize; 3];

fn position([nx, ny, _]: Point, i: usize) -> Point {
    [i % nx, i / nx % ny, i / (nx * ny)]
}

// A closing face can still have nonzero old mass and vice versa. The
// pressure and stress operators use the actual endpoint face topology.
pub(super) fn dual_mass(state: &State, a: Axis, p: Point) -> f64 {
    dual_mass_of(state, a, p, |q| state.size(q))
}

/// The same with sizes of the caller's choice.
pub(super) fn dual_mass_of(state: &State, a: Axis, p: Point, size: impl Fn(Point) -> f64) -> f64 {
    dual_sum(state, a, p, |i, q| {
        size(q) * state.wet_volume(i) * state.materials.density(state.liquid_fraction()[i])
    })
}

/// Half of the values of the voxels on both sides of a face, by their index
/// and position.
fn dual_sum(state: &State, a: Axis, p: Point, value: impl Fn(usize, Point) -> f64) -> f64 {
    let d = a.index();
    let grid = state.geometry();
    let n = grid.counts()[d];
    let value = |q| value(grid.cell_unchecked(q), q);
    if !state.periodic.0[d] && face_side(p[d], n).is_some() {
        return 0.5 * value(adjacent_cell(grid, a, p));
    }
    let mut low = p;
    low[d] = state.periodic.previous(d, p[d], n);
    0.5 * (value(low) + value(p))
}

/// Whether two masses or densities differ by less than a factor of two.
pub(super) fn similar(a: f64, b: f64) -> bool {
    (a > 0.5 * b) & (a < 2. * b)
}

pub(super) struct Dual<'a> {
    pub flux: MomentumFluxes<'a>,
    pub state: &'a State,
    pub dt: f64,
    pub axis: Axis,
    pub limited: bool,
    /// Expected change of the speeds over half of the step.
    pub shift: &'a [f64],
}

impl Dual<'_> {
    /// Correction of the speed that `donor` passes to its neighbour
    /// `receiver` on side `high` of axis `a`, together with `mass` in kg.
    /// Half of the monotonized central slope and the change of the donor over
    /// half of the step. Neither may pass a part of the difference to the
    /// neighbours, less what the donor loses during the step. A face in a wall
    /// takes part with the speed of the wall. The slope does not reach across the surface between water
    /// and air, and an implicit donor has none.
    fn correction(
        &self,
        [donor, receiver]: [Point; 2],
        (a, high): (Axis, bool),
        mass: f64,
        initial: &[f64],
        weights: &[f64],
    ) -> f64 {
        if !self.limited {
            return 0.;
        }
        let grid = self.state.geometry();
        let upstream = self
            .flux
            .momentum_neighbor(self.state, self.axis, donor, a, !high);
        let Some(upstream) = upstream else {
            return 0.;
        };
        let [q, d, r] = [upstream, donor, receiver].map(|p| grid.face_unchecked(self.axis, p));
        let own = -weights[d];
        let [behind, ahead] = [initial[d] - initial[q], initial[r] - initial[d]];
        if own <= 0. || behind * ahead <= 0. {
            return 0.;
        }
        let same = |i: usize, p: Point| {
            weights[i] == 0. || similar(-weights[i], own) || self.same_fluid(donor, p)
        };
        if !same(q, upstream) || !same(r, receiver) {
            return 0.;
        }
        let limit = behind.abs().min(ahead.abs());
        let slope = (0.25 * (behind + ahead).abs()).min(limit);
        let shift = self.shift[d];
        let half = slope + if ahead > 0. { shift } else { -shift };
        let most = limit * (1. - mass / own).max(0.);
        half.max(0.).min(most).copysign(ahead)
    }

    /// Whether two controls hold fluid of about the same density.
    fn same_fluid(&self, p: Point, q: Point) -> bool {
        let [a, b] = [p, q].map(|p| {
            let volume = dual_sum(self.state, self.axis, p, |i, p| {
                self.state.size(p) * self.state.wet_volume(i)
            });
            (dual_mass(self.state, self.axis, p), volume)
        });
        similar(a.0 * b.1, b.0 * a.1)
    }

    fn visit(&self, p: Point, mut callback: impl FnMut(Axis, bool, f64)) -> Result<(), Error> {
        for a in Axis::ALL {
            for upper in [false, true] {
                let rate = self
                    .flux
                    .dual_flux(self.state.periodic, self.axis, p, a, upper)?;
                if rate != 0. {
                    callback(
                        a,
                        upper,
                        checked(rate * if upper { -self.dt } else { self.dt })?,
                    );
                }
            }
        }
        Ok(())
    }

    // A control exports e = u + θ (u' - u). While at most half of its mass
    // m flows out, θ is zero. Beyond that θ = 1 - m / (2 out), so that the
    // part exported at the old speed stays at m / 2 and the scheme has no
    // jump. The mass balance then gives u' = u + Σ in (u_in - u) / D with
    // D = m - (1 - θ) out + in. Both speeds are convex combinations of the
    // original and incoming ones. Returns D, θ and the mass error in kg.
    fn weights(
        &self,
        next: &State,
        p: Point,
        max_volume_error_m3: f64,
    ) -> Result<(f64, f64, f64), Error> {
        let old_mass = dual_mass(self.state, self.axis, p);
        let new_mass = dual_mass(next, self.axis, p);
        let mut incoming = 0.;
        let mut outgoing = 0.;
        self.visit(p, |_, _, m| {
            incoming += m.max(0.);
            outgoing += (-m).max(0.);
        })?;
        let error = checked((new_mass - old_mass) + (outgoing - incoming))?.abs();
        let rho = self
            .state
            .materials
            .liquid()
            .density()
            .max(self.state.materials.gas().density());
        let budget = roundoff(
            512,
            rho * self.state.geometry().cell_volume() + old_mass + new_mass + incoming + outgoing,
        )? + rho * max_volume_error_m3;
        if error > budget {
            return Err(Error::Balance {
                stage: "moving dual mass",
                actual: error,
                budget,
            });
        }
        let moving = old_mass * moving_share(&[self.state, next], self.axis, p);
        let (mass, implicit) = if outgoing > 0.5 * moving {
            (0.5 * moving + incoming, 1. - 0.5 * moving / outgoing)
        } else {
            (moving - outgoing + incoming, 0.)
        };
        if !mass.is_normal() || mass <= 0. {
            return Err(Error::ArithmeticFailure);
        }
        Ok((mass, implicit, error))
    }

    /// Shares of the fluid beside a face that move at its speed at the start,
    /// on average and at the end of the step. None of it does at a pose that
    /// blocks the face.
    fn shares(&self, next: &State, p: Point) -> [f64; 3] {
        let at = |state: &State| {
            if state.face_active(self.axis, p) {
                moving_share(&[state], self.axis, p)
            } else {
                0.
            }
        };
        let mean = moving_share(&[self.state, next], self.axis, p);
        [at(self.state), mean, at(next)]
    }

    /// The fluid beside a face that does not move at its speed rests at the
    /// wall. Transport moves the mean share. The start and the end of the step
    /// have others, so some fluid stops or joins the flow. `speeds` are those
    /// of the face relative to the wall before and after transport. Returns
    /// the momentum left over, the fluid concerned in kg, and whether fluid
    /// that joins slows the flow down.
    fn settled(
        &self,
        next: &State,
        p: Point,
        [first, mean, last]: [f64; 3],
        speeds: [f64; 2],
    ) -> (f64, f64, bool) {
        let [old, new] = [self.state, next].map(|s| dual_mass(s, self.axis, p));
        let before = (first - mean) * old;
        // All fluid that enters or leaves the control moves.
        let after = (new - (1. - mean) * old) - last * new;
        let momentum = before * speeds[0] + after * speeds[1];
        let mixes = last > 0. && momentum * speeds[1] < 0.;
        (momentum, before.abs() + after.abs(), mixes)
    }

    fn update(
        &self,
        i: usize,
        p: Point,
        initial: &[f64],
        weights: &[f64],
        values: &[f64],
    ) -> Result<f64, Error> {
        let delta = self.gain(i, p, initial, weights, values)?;
        transported_speed(initial[i], delta, weights[i].abs())
    }

    /// The sum of [Self::receive] over all sides.
    fn gain(
        &self,
        i: usize,
        p: Point,
        initial: &[f64],
        weights: &[f64],
        values: &[f64],
    ) -> Result<f64, Error> {
        let mut delta = 0.;
        self.receive(i, p, initial, weights, values, |_, _, _, momentum| {
            delta += momentum;
        })?;
        Ok(delta)
    }

    /// Momentum in kg m/s that the incoming fluid adds relative to the
    /// initial speed of this control, for each of its sides. `add` receives
    /// the axis and side, the incoming mass in kg and the momentum.
    fn receive(
        &self,
        i: usize,
        p: Point,
        initial: &[f64],
        weights: &[f64],
        values: &[f64],
        mut add: impl FnMut(Axis, bool, f64, f64),
    ) -> Result<(), Error> {
        let u = initial[i];
        self.visit(p, |a, upper, mass| {
            if mass <= 0. {
                let to = self
                    .flux
                    .momentum_neighbor(self.state, self.axis, p, a, upper);
                if let Some(q) = to.filter(|_| weights[i] < 0.) {
                    let own = self.correction([p, q], (a, upper), -mass, initial, weights);
                    add(a, upper, 0., mass * own);
                }
                return;
            }
            let speed = if let Some(q) = self
                .flux
                .momentum_neighbor(self.state, self.axis, p, a, upper)
            {
                let index = self.state.geometry().face_unchecked(self.axis, q);
                if weights[index] > 0. {
                    values[index]
                } else {
                    let own = self.correction([q, p], (a, !upper), mass, initial, weights);
                    initial[index] + own
                }
            } else if self.axis != a && self.state.still_outside(a.index(), upper) {
                0.
            } else if self.axis == a
                || self.state.open.0[a.index()][usize::from(upper)]
                    .is_some_and(|b| b.pressure().is_some())
            {
                // At a pressure end extrapolate the same normal and
                // tangential speeds for backflow as for outward flux.
                if weights[i] > 0. { values[i] } else { u }
            } else {
                self.flux.momentum_donor(
                    self.state,
                    self.axis,
                    p,
                    (a, upper),
                    if upper { -mass } else { mass },
                    initial,
                )
            };
            add(a, upper, mass, mass * (speed - u));
        })
    }

    /// Momentum in kg m/s that a blocked control receives in the voxels below
    /// and above its face, and the fluid concerned in kg. The wall between
    /// both keeps them apart.
    fn received(
        &self,
        i: usize,
        p: Point,
        initial: &[f64],
        weights: &[f64],
        values: &[f64],
    ) -> Result<[(f64, f64); 2], Error> {
        let voxels = beside(self.state, self.axis, p);
        let resident = voxels.map(|q| {
            let cell = self.state.geometry().cell_unchecked(q);
            let density = self
                .state
                .materials
                .density(self.state.liquid_fraction()[cell]);
            0.5 * self.state.size(q) * self.state.wet_volume(cell) * density
        });
        let mut sides = resident.map(|mass| (0., mass));
        self.receive(
            i,
            p,
            initial,
            weights,
            values,
            |a, upper, mass, momentum| {
                // The rate of the control is the mean of both voxels.
                let part = if a == self.axis {
                    [f64::from(u8::from(!upper)), f64::from(u8::from(upper))]
                } else {
                    let rates = voxels.map(|q| {
                        let j = self.flux.j[a.index()][side_face(self.state, a, q, upper)];
                        // Into the control if fluid enters and out of it otherwise.
                        let inward = if upper { -j } else { j };
                        if mass > 0. {
                            inward.max(0.)
                        } else {
                            (-inward).max(0.)
                        }
                    });
                    let low = rates[0] / (rates[0] + rates[1]);
                    [low, 1. - low]
                };
                for (side, part) in sides.iter_mut().zip(part) {
                    side.0 += part * momentum;
                    side.1 += part * mass;
                }
            },
        )?;
        Ok(sides)
    }
}

/// Voxels below and above a face inside the tank or at a periodic seam.
fn beside(state: &State, a: Axis, p: Point) -> [Point; 2] {
    let d = a.index();
    let mut low = p;
    low[d] = state
        .periodic
        .previous(d, p[d], state.geometry().counts()[d]);
    [low, p]
}

/// Face of a voxel at its lower or upper end along `a`.
fn side_face(state: &State, a: Axis, mut p: Point, upper: bool) -> usize {
    p[a.index()] += usize::from(upper);
    state.geometry().face_unchecked(a, p)
}

// Repeated transverse transfers can seed a previously quiescent component
// with a tiny speed that underflows when forming rates or wall work. Only
// round a new signal from rest if both specific and mass-weighted kinetic
// energy have vanished. Divide first: even a subnormal impulse can move
// a light control by a representable amount.
fn transported_speed(old: f64, impulse: f64, mass: f64) -> Result<f64, Error> {
    let speed = old + impulse / mass;
    if old == 0. && speed * speed == 0. && speed * impulse == 0. {
        return Ok(0.);
    }
    checked(speed)
}

/// Momentum in kg m/s relative to the wall that a control beside it has left
/// over, because the wall blocks its face or covers another part of it.
struct Excess {
    face: usize,
    momentum: f64,
    /// Fluid that carries it in kg.
    mass: f64,
    /// Fluid at rest joins the flow through the face itself.
    mixes: bool,
    /// The voxel below or above a blocked face that holds the fluid.
    /// Otherwise it is in both.
    side: Option<bool>,
    body: Option<usize>,
}

/// The wall sets the speed on a blocked face, but the fluid there still has
/// the momentum it carried in. Pass the difference to the open faces around
/// it, and to the face itself if a part of it is open. The fluid must reach
/// them without crossing a wall, which can be thinner than two voxels. They
/// change by no more than the speed the wall took away. A wall without enough fluid nearby
/// keeps the rest. `keep` receives that momentum.
fn hand_over(
    next: &mut State,
    a: Axis,
    excess: &[Excess],
    mut keep: impl FnMut(&Excess, f64) -> Result<(), Error>,
) -> Result<(), Error> {
    let d = a.index();
    let dims = next.geometry().face_counts(a);
    let n = next.geometry().counts()[d];
    for item in excess {
        let p = position(dims, item.face);
        let mut open = [(0, 0.); 7];
        let mut total = 0.;
        if next.interior_face(a, p) {
            total = dual_mass(next, a, p) * moving_share(&[next], a, p);
            open[6] = (item.face, total);
        }
        let around = if item.mixes { 0 } else { 6 };
        for (k, slot) in open[..around].iter_mut().enumerate() {
            let (b, high) = (k / 2, k % 2 == 1);
            let mut voxels = beside(next, a, p).into_iter().zip([false, true]);
            let reached = if b == d {
                item.side.is_none_or(|side| side == high)
            } else {
                voxels.any(|(mut q, side)| {
                    q[b] += usize::from(high);
                    if next.periodic.0[b] && q[b] == next.geometry().counts()[b] {
                        q[b] = 0;
                    }
                    item.side.is_none_or(|own| own == side) && next.interior_face(Axis::ALL[b], q)
                })
            };
            // The end of the tank beside a face acts as a mirror. Layers of a
            // flow that does not change along b then stay alike.
            let length = if b == d { n } else { dims[b] };
            let mut q = p;
            q[b] = if high {
                if p[b] + 1 < length {
                    p[b] + 1
                } else if next.periodic.0[b] {
                    0
                } else if b != d {
                    p[b]
                } else {
                    continue;
                }
            } else if p[b] > 0 {
                p[b] - 1
            } else if next.periodic.0[b] {
                length - 1
            } else if b != d {
                p[b]
            } else {
                continue;
            };
            // At a mirror the face itself takes part again.
            if (reached || q == p) && next.interior_face(a, q) {
                let mass = dual_mass(next, a, q) * moving_share(&[next], a, q);
                *slot = (next.geometry().face_unchecked(a, q), mass);
                total += mass;
            }
        }
        let share = if total < item.mass {
            total / item.mass
        } else {
            1.
        };
        if total > 0. {
            let change = share * item.momentum / total;
            for (face, _) in open.into_iter().filter(|&(_, mass)| mass > 0.) {
                let u = &mut next.velocity[d][face];
                *u = transported_speed(*u, change, 1.)?;
            }
        }
        if share < 1. {
            keep(item, (1. - share) * item.momentum)?;
        }
    }
    Ok(())
}

/// Regular and general pieces of a row.
#[derive(Default)]
struct Runs {
    scratch: Vec<Run>,
    general: Vec<Run>,
    /// First and end position in the piece, and whether it is regular.
    pieces: Vec<(usize, usize, bool)>,
}

impl Runs {
    fn split(
        &mut self,
        regular: Option<&Regular>,
        axis: Axis,
        [first, j, k]: Point,
        len: usize,
        dims: Point,
    ) {
        self.pieces.clear();
        let Some(regular) = regular else {
            self.pieces.push((0, len, false));
            return;
        };
        regular.general(axis, [j, k], dims, &mut self.scratch, &mut self.general);
        let end = first + len;
        let mut x = first;
        for &(a, b) in self.general.iter().chain(&[(end, end)]) {
            let (a, b) = (a.clamp(x, end), b.min(end));
            if a > x {
                self.pieces.push((x - first, a - first, true));
            }
            if b > a {
                self.pieces.push((a - first, b - first, false));
            }
            x = x.max(b);
        }
    }
}

impl TransportWorkspace {
    pub(super) fn sweep_momentum(
        &mut self,
        state: &State,
        next: &mut State,
        sweep: &mut Sweep<'_>,
        report: &mut MovingTransportReport,
        memory: &mut Budget,
        mut cancel: impl FnMut() -> bool,
    ) -> Result<(), Error> {
        let mut shift = Vec::new();
        if let Some(history) = &mut self.history {
            history.record(state, sweep.velocity, sweep.dt, &mut cancel)?;
            shift = std::mem::take(&mut history.shift);
        }
        let result = self.sweep_with(state, next, sweep, report, memory, cancel, &mut shift);
        if let Some(history) = &mut self.history {
            history.shift = shift;
        }
        result
    }

    #[allow(clippy::too_many_arguments)]
    fn sweep_with(
        &mut self,
        state: &State,
        next: &mut State,
        sweep: &mut Sweep<'_>,
        report: &mut MovingTransportReport,
        memory: &mut Budget,
        cancel: impl FnMut() -> bool,
        shift: &mut Vec<f64>,
    ) -> Result<(), Error> {
        #[cfg(all(feature = "cuda", target_os = "linux", target_arch = "x86_64"))]
        {
            let mut device = self.sweep_device.take();
            let result = self.sweep_axes(
                state,
                next,
                sweep,
                report,
                memory,
                cancel,
                device.as_mut(),
                shift,
            );
            self.sweep_device = device;
            result
        }
        #[cfg(not(all(feature = "cuda", target_os = "linux", target_arch = "x86_64")))]
        self.sweep_axes(state, next, sweep, report, memory, cancel, None, shift)
    }

    #[allow(clippy::too_many_arguments)]
    fn sweep_axes(
        &self,
        state: &State,
        next: &mut State,
        sweep: &mut Sweep<'_>,
        report: &mut MovingTransportReport,
        memory: &mut Budget,
        mut cancel: impl FnMut() -> bool,
        device: Option<&mut Device>,
        shift: &mut Vec<f64>,
    ) -> Result<(), Error> {
        let grid = state.geometry();
        let cut = state.cut_cell_geometry().ok_or(Error::GeometryMismatch)?;
        let end = next.cut_cell_geometry().ok_or(Error::GeometryMismatch)?;
        let end = end.clone(); // shares the geometry
        // Periodic axes would need neighbors across the seam.
        let regular = if !self.whole_rows() || state.periodic.0 != [false; 3] {
            None
        } else {
            Some(Regular::new(state, cut, next, &end)?)
        };
        // The device takes the whole rows, if there are any.
        let mut device = device.filter(|_| regular.is_some());
        if let Some(some) = &mut device {
            let errors = (sweep.dt, report.max_volume_error_m3);
            if !some.begin(state, next, &self.j, errors, self.history.is_some())? {
                device = None;
            }
        }
        for a in Axis::ALL {
            let d = a.index();
            let dims = grid.face_counts(a);
            let n = grid.counts()[d];
            if let Some(history) = &self.history {
                history.center(a, shift, &mut cancel)?;
            }
            let dual = Dual {
                flux: MomentumFluxes {
                    uniform_velocity: [false; 3],
                    previous_pressure: None,
                    centered_interior: false,
                    grid,
                    j: &self.j,
                    mass_defect: &self.mass_defect,
                    interior: None,
                    local_donors: None,
                },
                state,
                dt: sweep.dt,
                axis: a,
                limited: self.history.is_some(),
                shift,
            };
            // The corrected volume and phase rates in q and h remain
            // live until the exchange ledger is complete. Reuse the
            // uncorrected rates instead for the signed update weights.
            let initial = &mut sweep.velocity[d];
            let weights = &mut sweep.rates[d];
            let weights_len = weights.len();
            let mut implicit = false;
            let leave_plain = device.is_some();
            let mut on_device = None;
            let volume_error = report.max_volume_error_m3;
            let weigh = |next: &State,
                         part: &mut (bool, f64),
                         i: usize,
                         weight: &mut f64,
                         initial: &mut f64|
             -> Result<(), Error> {
                let (implicit, largest) = part;
                *weight = 0.;
                let p = position(dims, i);
                if state.periodic.0[d] && p[d] == n {
                    return Ok(());
                }
                if state.face_active(a, p) || next.face_active(a, p) {
                    // A negative weight marks an explicit donor. A
                    // positive one is D / θ, which turns an update into
                    // the exported speed. Zero marks a fixed face or a
                    // duplicate seam.
                    let (mass, theta, error) = dual.weights(next, p, volume_error)?;
                    *weight = if theta > 0. {
                        checked(mass / theta)?
                    } else {
                        -mass
                    };
                    *implicit |= theta > 0.;
                    *largest = largest.max(error);
                } else if state.periodic.active_face(d, p[d], n) {
                    // A fixed internal velocity enters the neighboring
                    // dual control as a prescribed rigid-wall sample.
                    let x = grid.face_position(a, p).ok_or(Error::GeometryMismatch)?;
                    let wall = sweep.momentum_wall.get(cut.face_body(a, i))?;
                    *initial = wall.speed(d, x)?;
                }
                Ok(())
            };
            let fresh = &*next;
            in_rows(
                dims,
                weights,
                initial,
                &mut cancel,
                || ((false, 0f64), Runs::default(), None),
                |(part, runs, on_device), p, weights, initial| {
                    let row = dims[0] * (p[1] + dims[1] * p[2]) + p[0];
                    runs.split(regular.as_ref(), a, p, weights.len(), dims);
                    for (first, end, plain) in runs.pieces.drain(..) {
                        let own = &mut weights[first..end];
                        if !plain {
                            for (i, weight) in (first..end).zip(own) {
                                weigh(fresh, part, row + i, weight, &mut initial[i])?;
                            }
                            continue;
                        }
                        let p = [p[0] + first, p[1], p[2]];
                        if leave_plain {
                            own.fill(f64::NAN);
                            *on_device = Some(p);
                            continue;
                        }
                        let mut part_of_rest = (false, 0f64);
                        let error = Row::new(&dual, p).weights(
                            fresh,
                            p,
                            volume_error,
                            own,
                            |offset, weights| {
                                for (i, weight) in (first + offset..).zip(weights) {
                                    weigh(
                                        fresh,
                                        &mut part_of_rest,
                                        row + i,
                                        weight,
                                        &mut initial[i],
                                    )?;
                                }
                                Ok(())
                            },
                        )?;
                        part.0 |= part_of_rest.0;
                        part.1 = part.1.max(part_of_rest.1).max(error);
                    }
                    Ok(())
                },
                |((part, error), _, some)| {
                    implicit |= part;
                    on_device = on_device.or(some);
                    report.dual_mass_error_kg = report.dual_mass_error_kg.max(error);
                    Ok(())
                },
            )?;
            // Faces that still need their explicit update.
            let mut rest: Vec<usize> = Vec::new();
            let mut whole = true;
            if let (Some(device), Some(p)) = (&mut device, on_device) {
                let mut values = std::mem::take(&mut next.velocity[d]);
                let arrays = [&mut weights[..], &mut initial[..], &mut values[..]];
                let moved = device.momentum(&dual, next, p, arrays);
                next.velocity[d] = values;
                let error = moved?;
                report.dual_mass_error_kg = report.dual_mass_error_kg.max(error);
                let fresh = &*next;
                in_blocks(
                    weights,
                    initial,
                    &mut cancel,
                    || (false, 0f64),
                    |part, i, weight, initial| {
                        if weight.is_nan() {
                            weigh(fresh, part, i, weight, initial)?;
                        }
                        Ok(())
                    },
                    |(part, error)| {
                        implicit |= part;
                        report.dual_mass_error_kg = report.dual_mass_error_kg.max(error);
                        Ok(())
                    },
                )?;
                let (initial, weights) = (&*initial, &*weights);
                in_blocks(
                    &mut next.velocity[d],
                    &mut vec![(); weights_len], // takes no memory
                    &mut cancel,
                    Vec::new,
                    |rest, i, value, ()| {
                        if value.is_nan() {
                            *value = initial[i];
                            if weights[i] < 0. {
                                rest.try_reserve(1).map_err(|_| Error::AllocationFailed)?;
                                rest.push(i);
                            }
                        }
                        Ok(())
                    },
                    |part| {
                        rest.try_reserve(part.len())
                            .map_err(|_| Error::AllocationFailed)?;
                        rest.extend(part);
                        Ok(())
                    },
                )?;
                whole = false;
            } else {
                next.velocity[d].copy_from_slice(initial);
            }
            let values = &mut next.velocity[d];
            if implicit {
                let mut found: Vec<usize> = Vec::new();
                fold(
                    weights_len,
                    &mut cancel,
                    Vec::new,
                    |found, i| {
                        if weights[i] > 0. {
                            found.try_reserve(1).map_err(|_| Error::AllocationFailed)?;
                            found.push(i);
                        }
                        Ok(())
                    },
                    |part| {
                        let more = part.len();
                        found
                            .try_reserve(more)
                            .map_err(|_| Error::AllocationFailed)?;
                        found.extend(part);
                        Ok(())
                    },
                )?;
                const LIMIT: usize = 256;
                for it in 1..=LIMIT {
                    let mut change = 0f64;
                    let mut scale = 1f64;
                    for (k, &i) in found.iter().enumerate() {
                        if k % 8192 == 0 && cancel() {
                            return Err(Error::Cancelled);
                        }
                        let value = dual.update(i, position(dims, i), initial, weights, values)?;
                        change = change.max((value - values[i]).abs());
                        scale = scale.max(value.abs());
                        values[i] = value;
                    }
                    report.momentum_iterations = report.momentum_iterations.max(it);
                    let budget = roundoff(64, scale)?;
                    if change <= budget {
                        break;
                    }
                    if it == LIMIT {
                        return Err(Error::Balance {
                            stage: "swept momentum iteration",
                            actual: change,
                            budget,
                        });
                    }
                }
            }
            // An explicit update reads only exported and initial speeds. Whole
            // rows come first. They return the faces that they leave out.
            let (initial, weights) = (&*initial, &*weights);
            if whole {
                in_rows(
                    dims,
                    &mut values[..],
                    &mut vec![(); weights_len], // takes no memory
                    &mut cancel,
                    || (Vec::new(), Runs::default()),
                    |(rest, runs), p, values, _| {
                        let row = dims[0] * (p[1] + dims[1] * p[2]) + p[0];
                        runs.split(regular.as_ref(), a, p, values.len(), dims);
                        let mut leave = |first: usize, end: usize| {
                            rest.try_reserve(end - first)
                                .map_err(|_| Error::AllocationFailed)?;
                            rest.extend((row + first..row + end).filter(|&i| weights[i] < 0.));
                            Ok::<_, Error>(())
                        };
                        for (first, end, plain) in runs.pieces.drain(..) {
                            if !plain {
                                leave(first, end)?;
                                continue;
                            }
                            let kernel = Row::new(&dual, [p[0] + first, p[1], p[2]]);
                            let mut fresh = [0.; LANES];
                            for start in (first..end).step_by(LANES) {
                                let stop = end.min(start + LANES);
                                let fresh = &mut fresh[..stop - start];
                                let done = kernel.update(start - first, initial, weights, fresh);
                                #[cfg(test)]
                                for faces in &self.row_faces[..2 - usize::from(done)] {
                                    use std::sync::atomic::Ordering::Relaxed;
                                    faces.fetch_add(stop - start, Relaxed);
                                }
                                if done {
                                    values[start..stop].copy_from_slice(fresh);
                                } else {
                                    leave(start, stop)?;
                                }
                            }
                        }
                        Ok(())
                    },
                    |(part, _)| {
                        rest.try_reserve(part.len())
                            .map_err(|_| Error::AllocationFailed)?;
                        rest.extend(part);
                        Ok(())
                    },
                )?;
            }
            in_order(
                &mut values[..],
                rest.len(),
                &mut cancel,
                |values, k| {
                    let i = rest[k];
                    dual.update(i, position(dims, i), initial, weights, values)
                },
                |values, k, speed| {
                    values[rest[k]] = speed;
                    Ok(())
                },
            )?;
            drop(rest);
            let initial = &mut sweep.velocity[d];
            let values = &next.velocity[d];
            // Speeds of the implicit controls themselves, by ascending face.
            let mut updated: Vec<(usize, f64)> = Vec::new();
            if implicit {
                fold(
                    weights_len,
                    &mut cancel,
                    Vec::new,
                    |found, i| {
                        if weights[i] > 0. {
                            let p = position(dims, i);
                            let delta = dual.gain(i, p, initial, weights, values)?;
                            let (mass, _, _) = dual.weights(next, p, volume_error)?;
                            found.try_reserve(1).map_err(|_| Error::AllocationFailed)?;
                            found.push((i, transported_speed(initial[i], delta, mass)?));
                        }
                        Ok(())
                    },
                    |found| {
                        let more = found.len();
                        updated
                            .try_reserve(more)
                            .map_err(|_| Error::AllocationFailed)?;
                        updated.extend(found);
                        Ok(())
                    },
                )?;
            }
            let end_speed = |i: usize, value: f64| -> Result<f64, Error> {
                if weights[i] <= 0. {
                    return Ok(value);
                }
                let k = updated.binary_search_by_key(&i, |&(i, _)| i);
                Ok(updated[k.map_err(|_| Error::GeometryMismatch)?].1)
            };
            // Whole rows hold only open faces. Without implicit controls the
            // work that remains is all at walls and ends.
            let rows = regular.as_ref().filter(|_| !implicit);
            let mut excess: Vec<Excess> = Vec::new();
            let collect = |found: &mut Vec<Excess>, i: usize| -> Result<(), Error> {
                let p = position(dims, i);
                if !state.periodic.active_face(d, p[d], n) {
                    return Ok(());
                }
                let body = || end.face_body(a, i).or_else(|| cut.face_body(a, i));
                let mut push = |momentum, mass, mixes, side| -> Result<(), Error> {
                    if checked(momentum)? != 0. {
                        found.try_reserve(1).map_err(|_| Error::AllocationFailed)?;
                        found.push(Excess {
                            face: i,
                            momentum,
                            mass,
                            mixes,
                            side,
                            body: body(),
                        });
                    }
                    Ok(())
                };
                if weights[i] == 0. {
                    if next.face_active(a, p) {
                        return Ok(());
                    }
                    let sides = dual.received(i, p, initial, weights, values)?;
                    for (side, (momentum, mass)) in [false, true].into_iter().zip(sides) {
                        push(momentum, mass, false, Some(side))?;
                    }
                    Ok(())
                } else {
                    let shares = dual.shares(next, p);
                    if shares == [1.; 3] {
                        return Ok(());
                    }
                    // Only a body covers a part of a face.
                    let speed = match body() {
                        Some(id) => {
                            let x = grid.face_position(a, p).ok_or(Error::GeometryMismatch)?;
                            sweep.momentum_wall.get(Some(id))?.speed(d, x)?
                        }
                        None => 0.,
                    };
                    let speeds = [initial[i], end_speed(i, values[i])?].map(|u| u - speed);
                    let (momentum, mass, mixes) = dual.settled(next, p, shares, speeds);
                    push(momentum, mass, mixes, None)
                }
            };
            in_rows(
                dims,
                &mut vec![(); weights_len], // takes no memory
                &mut vec![(); weights_len],
                &mut cancel,
                || (Vec::new(), Runs::default()),
                |(found, runs), p, row, _| {
                    let start = dims[0] * (p[1] + dims[1] * p[2]) + p[0];
                    runs.split(rows, a, p, row.len(), dims);
                    for (first, end, _) in runs.pieces.drain(..).filter(|piece| !piece.2) {
                        for i in start + first..start + end {
                            collect(found, i)?;
                        }
                    }
                    Ok(())
                },
                |(found, _)| {
                    let more = found.len();
                    excess
                        .try_reserve(more)
                        .map_err(|_| Error::AllocationFailed)?;
                    excess.extend(found);
                    Ok(())
                },
            )?;
            let used = memory.used;
            memory.charge(excess.capacity() * size_of::<Excess>())?;
            memory.charge(updated.capacity() * size_of::<(usize, f64)>())?;
            memory.used = used;
            // A just-covered face participates up to the end of transport,
            // then becomes a closed sample for the endpoint operator.
            let mut values = std::mem::take(&mut next.velocity[d]);
            let close = |i: usize, value: &mut f64, initial: &mut f64| -> Result<(), Error> {
                // Retain the exported speeds, including those of
                // pressure half-cells, for the exchange ledger.
                if weights[i] > 0. {
                    *initial = *value;
                    *value = end_speed(i, *value)?;
                }
                let p = position(dims, i);
                if !next.face_active(a, p) {
                    *value = face_side(p[d], n)
                        .and_then(|side| next.prescribed_normal(a, side, p))
                        .unwrap_or(0.);
                }
                Ok(())
            };
            let closed = in_rows(
                dims,
                &mut values,
                initial,
                &mut cancel,
                Runs::default,
                |runs, p, values, initial| {
                    let start = dims[0] * (p[1] + dims[1] * p[2]) + p[0];
                    runs.split(rows, a, p, values.len(), dims);
                    for (first, end, _) in runs.pieces.drain(..).filter(|piece| !piece.2) {
                        for i in first..end {
                            close(start + i, &mut values[i], &mut initial[i])?;
                        }
                    }
                    Ok(())
                },
                |_| Ok(()),
            );
            next.velocity[d] = values;
            closed?;
            let kept = &mut report.wall_momentum_kg_m_s[d];
            hand_over(next, a, &excess, |item, momentum| {
                *kept = checked(*kept + momentum)?;
                if let Some(id) = item.body {
                    let p = position(dims, item.face);
                    let x = grid.face_position(a, p).ok_or(Error::GeometryMismatch)?;
                    let mut force = [0.; 3];
                    force[d] = checked(momentum / sweep.dt)?;
                    let pivot = sweep.momentum_wall.get(Some(id))?.pivot_m;
                    let load = sweep.loads.get_mut(id).ok_or(Error::InvalidSolidMotion)?;
                    for (load, part) in load.iter_mut().zip(column(x, force, pivot)?) {
                        *load = checked(*load + part)?;
                    }
                }
                Ok(())
            })?;
            state.periodic.copy_seam(grid, a, initial);
            state.periodic.copy_seam(grid, a, &mut next.velocity[d]);
        }
        Ok(())
    }
}

#[test]
fn a_transverse_tail_from_rest_must_have_resolvable_energy() {
    for sign in [-1., 1.] {
        let tiny = sign * f64::MIN_POSITIVE;
        assert_eq!(transported_speed(0., tiny, 2.).unwrap(), 0.);
        assert_eq!(transported_speed(0., tiny, 0.5).unwrap(), 0.);
        assert_eq!(transported_speed(tiny, 0., 1.).unwrap(), tiny);
        assert_eq!(
            transported_speed(0., tiny / 2., tiny.abs()).unwrap(),
            sign / 2.
        );
        // Specific energy underflows, but the total energy remains finite.
        assert_eq!(transported_speed(0., sign, 1e200).unwrap(), sign / 1e200);
    }
    assert_eq!(
        transported_speed(0., f64::INFINITY, 1.),
        Err(Error::ArithmeticFailure)
    );
}
