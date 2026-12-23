//! Transport the staggered momentum with the same primal mass transfers
//! that changed the contents of the two adjoining half cells.
use super::{
    Axis, Error, MovingTransportReport, State, Sweep, TransportWorkspace, checked, roundoff,
};
use crate::voxel_material::transport::{MomentumFluxes, adjacent_cell, face_side};

type Point = [usize; 3];

fn position([nx, ny, _]: Point, i: usize) -> Point {
    [i % nx, i / nx % ny, i / (nx * ny)]
}

// A closing face can still have nonzero old mass and vice versa. The
// pressure and stress operators use the actual endpoint face topology.
fn dual_mass(state: &State, a: Axis, p: Point) -> f64 {
    let d = a.index();
    let grid = state.geometry();
    let n = grid.counts()[d];
    let mass = |q| {
        let i = grid.cell_unchecked(q);
        state.wet_volume(i) * state.materials.density(state.liquid_fraction()[i])
    };
    if !state.periodic.0[d] && face_side(p[d], n).is_some() {
        return 0.5 * mass(adjacent_cell(grid, a, p));
    }
    let mut low = p;
    low[d] = state.periodic.previous(d, p[d], n);
    0.5 * (mass(low) + mass(p))
}

struct Dual<'a> {
    flux: MomentumFluxes<'a>,
    state: &'a State,
    dt: f64,
    axis: Axis,
}

impl Dual<'_> {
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

    // A negative denominator indicates an explicit donor. A positive
    // denominator means that a small control exports its updated speed.
    // Both updates are convex combinations of the original speed and
    // incoming speeds. A zero marks a fixed face or a duplicate seam.
    fn weights(
        &self,
        next: &State,
        p: Point,
        report: &mut MovingTransportReport,
    ) -> Result<f64, Error> {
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
        )? + rho * report.max_volume_error_m3;
        if error > budget {
            return Err(Error::Balance {
                stage: "moving dual mass",
                actual: error,
                budget,
            });
        }
        report.dual_mass_error_kg = report.dual_mass_error_kg.max(error);
        let implicit = old_mass == 0. || new_mass == 0. || outgoing > 0.5 * old_mass;
        let mass = if implicit {
            old_mass + incoming
        } else {
            old_mass - outgoing + incoming
        };
        if !mass.is_normal() || mass <= 0. {
            return Err(Error::ArithmeticFailure);
        }
        Ok(if implicit { mass } else { -mass })
    }

    fn update(
        &self,
        i: usize,
        p: Point,
        initial: &[f64],
        weights: &[f64],
        values: &[f64],
    ) -> Result<f64, Error> {
        let u = initial[i];
        let mut delta = 0.;
        self.visit(p, |a, upper, mass| {
            if mass <= 0. {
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
                    initial[index]
                }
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
            delta += mass * (speed - u);
        })?;
        transported_speed(u, delta, weights[i].abs())
    }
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

impl TransportWorkspace {
    pub(super) fn sweep_momentum(
        &mut self,
        state: &State,
        next: &mut State,
        sweep: &mut Sweep<'_>,
        report: &mut MovingTransportReport,
        mut cancel: impl FnMut() -> bool,
    ) -> Result<(), Error> {
        let grid = state.geometry();
        let cut = state.cut_cell_geometry().ok_or(Error::GeometryMismatch)?;
        for a in Axis::ALL {
            let d = a.index();
            let dims = grid.face_counts(a);
            let n = grid.counts()[d];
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
            };
            // The corrected volume and phase rates in q and h remain
            // live until the exchange ledger is complete. Reuse the
            // uncorrected rates instead for the signed update weights.
            let initial = &mut sweep.velocity[d];
            let weights = &mut sweep.rates[d];
            let mut implicit = false;
            for (i, w) in weights.iter_mut().enumerate() {
                if i % 4096 == 0 && cancel() {
                    return Err(Error::Cancelled);
                }
                let p = position(dims, i);
                *w = 0.;
                if state.periodic.0[d] && p[d] == n {
                    continue;
                }
                if state.face_active(a, p) || next.face_active(a, p) {
                    *w = dual.weights(next, p, report)?;
                    implicit |= *w > 0.;
                } else if state.periodic.active_face(d, p[d], n) {
                    // A fixed internal velocity enters the neighboring
                    // dual control as a prescribed rigid-wall sample.
                    let x = grid.face_position(a, p).ok_or(Error::GeometryMismatch)?;
                    initial[i] = sweep.momentum_wall.get(cut.face_body(a, i))?.speed(d, x)?;
                }
                next.velocity[d][i] = initial[i];
            }
            let values = &mut next.velocity[d];
            if implicit {
                const LIMIT: usize = 256;
                for it in 1..=LIMIT {
                    let mut change = 0f64;
                    let mut scale = 1f64;
                    for (i, &weight) in weights.iter().enumerate() {
                        if i % 8192 == 0 && cancel() {
                            return Err(Error::Cancelled);
                        }
                        if weight <= 0. {
                            continue;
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
            for (i, &w) in weights.iter().enumerate() {
                if i % 4096 == 0 && cancel() {
                    return Err(Error::Cancelled);
                }
                if w < 0. {
                    values[i] = dual.update(i, position(dims, i), initial, weights, values)?;
                }
            }
            // A just-covered face participates up to the end of transport,
            // then becomes a closed sample for the endpoint operator.
            for i in 0..weights.len() {
                let p = position(dims, i);
                // Retain the actual donor speeds, including the solution
                // at implicit pressure half-cells, for the exchange ledger.
                if weights[i] > 0. {
                    initial[i] = next.velocity[d][i];
                }
                if !next.face_active(a, p) {
                    next.velocity[d][i] = face_side(p[d], n)
                        .and_then(|side| next.prescribed_normal(a, side, p))
                        .unwrap_or(0.);
                }
            }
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
