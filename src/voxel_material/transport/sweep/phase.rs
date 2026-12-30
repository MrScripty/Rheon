//! Bounded finite-volume phase update on a changing fluid domain.
mod aperture;
mod fragment;
mod outlet;
mod rows;
mod tag;
pub(in crate::voxel_material) use fragment::fragment_plane;
mod work;
use super::{
    Budget, Error, MovingTransportReport, State, Sweep, TransportWorkspace, branches::Graph,
    checked,
};
use crate::Axis;
use crate::voxel_material::{
    coordinate,
    ordered::{fold, in_order, in_order_by},
    roundoff,
    transport::{
        COURANT_LIMIT, Donor, PhaseDonors, donor, geometric, net_open_volume, phase, scalar,
    },
};
pub(super) use work::Work;

type Traces = [Vec<f64>; 3];

#[derive(Clone, Copy)]
struct Face {
    axis: Axis,
    high: bool,
    p: [usize; 3],
    index: usize,
    rate: f64,
    patch: Option<usize>,
    other: usize,
}
impl Face {
    fn leaves(self) -> bool {
        (self.rate > 0.) == self.high
    }
    fn incoming(self, state: &State) -> Result<Donor, Error> {
        if self.patch.is_some() {
            Ok(Donor::Cell(self.other))
        } else {
            donor(state, self.axis, self.p, self.rate)
        }
    }
}

fn faces<'a>(
    state: &'a State,
    q: &'a Traces,
    graph: &'a Graph<'_>,
    cell: usize,
) -> impl Iterator<Item = Face> + 'a {
    let grid = state.geometry();
    let pos = coordinate(grid, cell);
    let mac = (cell < graph.n)
        .then_some(())
        .into_iter()
        .flat_map(move |_| Axis::ALL)
        .flat_map(move |axis| {
            [false, true].into_iter().filter_map(move |high| {
                let d = axis.index();
                let mut p = pos;
                p[d] = state
                    .periodic
                    .canonical_face(d, p[d] + usize::from(high), grid.counts()[d]);
                let index = grid.face_unchecked(axis, p);
                let rate = q[d][index];
                (rate != 0.).then_some(Face {
                    axis,
                    high,
                    p,
                    index,
                    rate,
                    patch: None,
                    other: 0,
                })
            })
        });
    let parts = graph.contacts(cell).filter_map(|(id, a, high)| {
        (a.rate != 0.).then_some(Face {
            axis: a.axis,
            high,
            p: [0; 3],
            index: a.face.unwrap_or_default(),
            rate: a.rate,
            patch: Some(id),
            other: a.nodes[usize::from(high)],
        })
    });
    mac.chain(parts)
}

fn phases(volume: f64, f: f64) -> [f64; 2] {
    [volume * f, volume * (1. - f)]
}

// An absolute epsilon test can terminate before a dilute constituent
// reaches the last cell of a chain. Scale the change locally, allowing
// two subnormal spacings at the bottom of the range for a 32ε tolerance.
fn relative_change(a: f64, b: f64) -> f64 {
    let scale = a.max(b).min((1. - a).max(1. - b));
    (a - b).abs() / scale.max(f64::MIN_POSITIVE / 16.)
}

// A constant fraction has no orientation. Preserve it exactly when all
// contributing traces agree. Otherwise even the last bit of a quotient
// can orient a plane and spuriously separate a uniform incoming mixture.
struct Inventory {
    volume: [f64; 2],
    /// Sum of the amounts of each phase without their signs.
    gross: [f64; 2],
    uniform: Option<f64>,
}

impl Inventory {
    fn new(v: f64, f: f64) -> Self {
        Self {
            volume: phases(v, f),
            gross: phases(v, f),
            uniform: (v > 0.).then_some(f),
        }
    }

    fn add(&mut self, amount: f64, f: f64) {
        if amount == 0. {
            return;
        }
        if self.volume == [0.; 2] {
            self.uniform = Some(f);
        } else if self.uniform != Some(f) {
            self.uniform = None;
        }
        let [water, gas] = phases(amount, f);
        self.volume[0] += water;
        self.volume[1] += gas;
        self.gross[0] += water.abs();
        self.gross[1] += gas.abs();
    }

    /// Amounts of both phases without what is only rounding. A surface that
    /// leaves a voxel would otherwise leave such a trace behind. Traces spread,
    /// and each needs a surface of its own.
    fn settled(&self) -> [f64; 2] {
        /// Water that thins out in gas never ends on its own. Gas in water
        /// does, because its fraction is the difference to one.
        const VANISHED: f64 = 1e-20;
        let [water, gas] = std::array::from_fn(|i| {
            let rounding = 16. * f64::EPSILON * self.gross[i];
            if self.volume[i] > rounding {
                self.volume[i]
            } else {
                0.
            }
        });
        if water + gas == 0. {
            // A voxel that all but closes can keep less than that of both.
            return self.volume.map(|v| v.max(0.));
        }
        [if water > VANISHED * gas { water } else { 0. }, gas]
    }

    fn fraction(&self, cell: usize, tolerance: f64) -> Result<f64, Error> {
        let [water, gas] = self.volume;
        // The complement of a rounded trace can withdraw the final gas
        // ulp twice. Accept only roundoff at an exhausted phase. Keep
        // the signed amounts for the balance check, including that error.
        if water < -tolerance || gas < -tolerance || water + gas <= 0. {
            return Err(Error::InvalidFraction { cell });
        }
        let f = self.uniform.unwrap_or_else(|| {
            let [water, gas] = self.settled();
            water / (water + gas)
        });
        if !(0.0..=1.).contains(&f) {
            return Err(Error::InvalidFraction { cell });
        }
        Ok(f)
    }
}

/// Phase traces on the outlets of one row.
struct Row {
    /// Initial fraction, if the row needs the coupled solve.
    implicit: Option<f64>,
    courant: f64,
    /// Number of traces found, in the order of the outgoing faces.
    len: usize,
}

/// A voxel without patches has at most six faces.
type Outlets = [(usize, usize, f64); 6];

enum Found {
    Row(Row, Outlets),
    /// A row with patches can have more outlets.
    Patched(Row, Vec<f64>),
    /// Needs the openings, which are only prepared for such rows.
    Shared,
}

struct Rows<'a, 'b> {
    state: &'a State,
    dt: f64,
    graph: &'a Graph<'b>,
    q: &'a Traces,
    /// Treat voxels with one fluid together.
    whole: bool,
}

impl Rows<'_, '_> {
    /// Time step divided by the size of a voxel. Everything else about the
    /// voxel is in units of the lattice.
    fn step(&self, i: usize) -> f64 {
        self.dt / self.size(i)
    }

    fn size(&self, i: usize) -> f64 {
        // Divided voxels only exist in the core.
        if self.state.stretch.is_none() || i >= self.graph.n {
            return 1.;
        }
        self.state.size(coordinate(self.state.geometry(), i))
    }

    fn edges(&self, i: usize) -> impl Iterator<Item = Face> + '_ {
        faces(self.state, self.q, self.graph, i)
    }

    fn traces(
        &self,
        next: &mut State,
        flags: &mut [f64],
        work: &mut Work,
        report: &mut MovingTransportReport,
        walls: super::Walls<'_>,
        cancel: impl FnMut() -> bool,
    ) -> Result<(), Error> {
        let mut shared = Vec::new();
        let mut cancel = cancel;
        let rest = self.one_fluid_traces(next, flags, report, &mut cancel)?;
        let mut accept = |next: &mut State, flags: &mut [f64], work: &mut Work, i, row: Row| {
            report.volume_courant = report.volume_courant.max(row.courant);
            report.implicit_cells += usize::from(row.implicit.is_some());
            work.mark(flags, i, row.implicit.is_some());
            work.set(next, i, row.implicit.unwrap_or(0.));
        };
        let store = |next: &mut State, work: &mut Work, i, row: &Row, traces: &[f64]| {
            let faces = self.edges(i).filter(|a| a.leaves());
            for (a, &trace) in faces.zip(&traces[..row.len]) {
                work.store(next, a, trace);
            }
        };
        // Voxels that hold both a wall and the surface cost far more than
        // others, and often follow each other.
        in_order_by(
            8,
            &mut (&mut *next, &mut *flags, &mut *work),
            rest.len(),
            &mut cancel,
            |(next, _, _), k| -> Result<_, Error> {
                let i = rest[k];
                if i >= self.graph.n || self.graph.contacts(i).next().is_some() {
                    let mut traces = vec![0.; self.edges(i).count()];
                    let mut shared = false;
                    let row = self.row(next, i, walls, &mut traces, |face, plane| {
                        if aperture::needs_sweep(self.graph, face, plane)? {
                            shared = true;
                            return Err(Error::GeometryMismatch);
                        }
                        Ok(None)
                    });
                    return if shared {
                        Ok(Found::Shared)
                    } else {
                        Ok(Found::Patched(row?, traces))
                    };
                }
                let mut traces = [0.; 6];
                let row = self.row(next, i, walls, &mut traces, |_, _| Ok(None))?;
                let mut outlets = Outlets::default();
                if row.len > 0 {
                    let faces = self.edges(i).filter(|a| a.leaves());
                    for ((out, a), trace) in outlets.iter_mut().zip(faces).zip(traces) {
                        *out = (a.axis.index(), a.index, trace);
                    }
                }
                Ok(Found::Row(row, outlets))
            },
            |(next, flags, work), k, found| {
                let i = rest[k];
                let row = match found {
                    Found::Row(row, outlets) => {
                        for &(d, index, trace) in &outlets[..row.len] {
                            next.velocity[d][index] = trace;
                        }
                        row
                    }
                    Found::Patched(row, traces) => {
                        store(next, work, i, &row, &traces);
                        row
                    }
                    Found::Shared => {
                        shared.push(i);
                        return Ok(());
                    }
                };
                accept(next, flags, work, i, row);
                Ok(())
            },
        )?;
        if shared.is_empty() {
            return Ok(());
        }
        let openings = aperture::Openings::new(self.graph, walls, self.dt, &mut cancel)?;
        // Each row may use the whole allowance. Charge the rows in order, so
        // that the limit is reached at the same row on any number of threads.
        let allowance = openings.allowance();
        let mut rest = allowance;
        in_order_by(
            1,
            &mut (next, flags, work),
            shared.len(),
            &mut cancel,
            |(next, _, _), k| {
                let i = shared[k];
                let mut left = allowance;
                let mut traces = vec![0.; self.edges(i).count()];
                let row = self.row(next, i, walls, &mut traces, |face, plane| {
                    openings.trace(face, plane, self.graph, &mut left)
                })?;
                Ok((row, traces, allowance - left))
            },
            |(next, flags, work), k, (row, traces, used)| {
                rest = rest.checked_sub(used).ok_or(Error::MovingGeometry(
                    crate::CutCellError::RasterizationLimit,
                ))?;
                store(next, work, shared[k], &row, &traces);
                accept(next, flags, work, shared[k], row);
                Ok(())
            },
        )
    }

    // A resolved donor can send the last of either phase because the
    // staggered update handles large mass exports implicitly. When the
    // volume exported reaches the old fluid volume, solve the coupled
    // throughflow with all inflows included.
    fn row(
        &self,
        next: &State,
        i: usize,
        walls: super::Walls<'_>,
        traces: &mut [f64],
        mut opening: impl FnMut(Face, Option<geometric::PatchPlane>) -> Result<Option<f64>, Error>,
    ) -> Result<Row, Error> {
        let state = self.state;
        let grid = state.geometry();
        let (old, new) = self.graph.volumes(state, next, i);
        if old == 0. && new == 0. {
            return Ok(Row {
                implicit: None,
                courant: 0.,
                len: 0,
            });
        }
        let dt = self.step(i);
        let mut outgoing = 0.;
        let mut incoming = 0.;
        let mut amounts = [[0.; 2]; 3];
        for a in self.edges(i) {
            let amount = dt * a.rate;
            amounts[a.axis.index()][usize::from(a.high)] += amount;
            if a.leaves() {
                outgoing += amount.abs();
            } else {
                incoming += amount.abs();
            }
        }
        let c = scalar(outgoing.max(incoming) / grid.cell_volume())?;
        if c > COURANT_LIMIT {
            return Err(Error::Courant {
                actual: c,
                limit: COURANT_LIMIT,
            });
        }
        let mut row = Row {
            implicit: None,
            courant: c,
            len: 0,
        };
        let f = self.graph.initial(state, i);
        if old == 0. || new == 0. || outgoing >= old * (1. - 64. * f64::EPSILON) {
            return Ok(Row {
                implicit: Some(f),
                ..row
            });
        }
        if outgoing == 0. {
            return Ok(row);
        }
        let mut difference = 0.;
        let out = || self.edges(i).filter(|a| a.leaves());
        let mut record = |a: Face, trace: f64| {
            traces[row.len] = trace;
            row.len += 1;
            difference += dt * a.rate.abs() * (trace - f);
        };
        let profile = outlet::Profile::fit(self, i, walls);
        let normal = if i < self.graph.n {
            let old_parts = self.graph.parts.as_ref().map(|p| p.old);
            let plane = geometric::moving_plane(state, i, new, amounts, old_parts)?;
            let patch = plane.patch_plane();
            for a in out() {
                let trace = if let Some(value) = profile.and_then(|p| p.trace(self, a)) {
                    value
                } else if let Some(value) = opening(a, patch)? {
                    value
                } else {
                    plane.trace(a.axis, a.high, dt * a.rate.abs() / old)?
                };
                record(a, trace);
            }
            plane.normal()
        } else if let Some(plane) = fragment::Plane::fit(self, i)? {
            let patch = plane.patch_plane(new, amounts);
            for a in out() {
                let trace = if let Some(value) = profile.and_then(|p| p.trace(self, a)) {
                    value
                } else if let Some(value) = opening(a, Some(patch))? {
                    value
                } else {
                    plane.trace(a, dt * a.rate.abs(), &patch)?
                };
                record(a, trace);
            }
            plane.normal()
        } else {
            for a in out() {
                record(a, profile.and_then(|p| p.trace(self, a)).unwrap_or(f));
            }
            [0.; 3]
        };
        let water = difference > 0.;
        let phase = if water { f } else { 1. - f };
        let headroom = (old - outgoing) * phase;
        let bound = headroom * (1. - 64. * f64::EPSILON);
        if difference.abs() > bound {
            let export = geometric::Export::fit(
                normal,
                water,
                outgoing * phase + bound,
                out()
                    .zip(&*traces)
                    .map(|(a, &trace)| (a.axis.index(), dt * a.rate.abs(), trace)),
            );
            for (a, trace) in out().zip(traces) {
                *trace = export.trace(a.axis.index(), *trace);
            }
        }
        Ok(row)
    }

    fn mix(
        &self,
        next: &mut State,
        flags: &[f64],
        work: &mut Work,
        report: &mut MovingTransportReport,
        mut cancel: impl FnMut() -> bool,
    ) -> Result<(), Error> {
        // Only inflow from other implicit cells couples the rows. A
        // completely dry endpoint supplies its final outgoing traces
        // before its stored fraction is cleared.
        if report.implicit_cells > 0 {
            const TOL: f64 = 32. * f64::EPSILON;
            const LIMIT: usize = 256;
            for it in 1..=LIMIT {
                let mut delta = 0f64;
                for i in 0..self.graph.len() {
                    if i % 4096 == 0 && cancel() {
                        return Err(Error::Cancelled);
                    }
                    if !work.implicit(flags, i) {
                        continue;
                    }
                    let (v0, _) = self.graph.volumes(self.state, next, i);
                    let dt = self.step(i);
                    let mut parts = Inventory::new(v0, self.graph.initial(self.state, i));
                    for a in self.edges(i).filter(|a| !a.leaves()) {
                        let value = match a.incoming(self.state)? {
                            Donor::Cell(j) if work.implicit(flags, j) => work.get(next, j),
                            Donor::Cell(_) => work.trace(next, a),
                            Donor::Reservoir(b) => b.liquid_fraction,
                        };
                        parts.add(dt * a.rate.abs(), value);
                    }
                    let f = parts.fraction(i, 0.)?;
                    let prior = work.get(next, i);
                    delta = delta.max(relative_change(prior, f));
                    work.set(next, i, f);
                }
                report.phase_iterations = it;
                if delta <= TOL {
                    break;
                }
                if it == LIMIT {
                    return Err(Error::Balance {
                        stage: "swept phase iteration",
                        actual: delta,
                        budget: TOL,
                    });
                }
            }
            for i in 0..self.graph.len() {
                if !work.implicit(flags, i) {
                    continue;
                }
                let value = work.get(next, i);
                for a in self.edges(i).filter(|a| a.leaves()) {
                    work.store(next, a, value);
                }
                if self.graph.volumes(self.state, next, i).1 == 0. {
                    work.set(next, i, 0.);
                }
            }
        }
        for axis in Axis::ALL {
            self.state.periodic.copy_seam(
                self.state.geometry(),
                axis,
                &mut next.velocity[axis.index()],
            );
        }
        Ok(())
    }

    fn advance(
        &self,
        next: &mut State,
        workspace: &TransportWorkspace,
        work: &mut Work,
        report: &mut MovingTransportReport,
        mut cancel: impl FnMut() -> bool,
    ) -> Result<(), Error> {
        let fragment_error = report.max_fragment_error_m3;
        let (flags, residual) = (&workspace.mass_defect, &workspace.residual);
        let (rest, largest) = self.one_fluid_balance(next, flags, residual, &mut cancel)?;
        report.max_phase_error_m3 = report.max_phase_error_m3.max(largest);
        in_order(
            &mut (next, work),
            rest.len(),
            &mut cancel,
            |(next, work), k| self.balance(next, workspace, work, fragment_error, rest[k]),
            |(next, work), k, balance| {
                let i = rest[k];
                if let Some((value, difference)) = balance {
                    work.set(next, i, value);
                    report.max_phase_error_m3 = report.max_phase_error_m3.max(difference);
                }
                Ok(())
            },
        )
    }

    /// New fraction of one wet row and its largest phase error in m³.
    fn balance(
        &self,
        next: &State,
        workspace: &TransportWorkspace,
        work: &Work,
        fragment_error: f64,
        i: usize,
    ) -> Result<Option<(f64, f64)>, Error> {
        let (v0, v1) = self.graph.volumes(self.state, next, i);
        if v0 == 0. && v1 == 0. {
            return Ok(None);
        }
        let mut parts = Inventory::new(v0, self.graph.initial(self.state, i));
        let mut scale = v0 + v1;
        let dt = self.step(i);
        for a in self.edges(i) {
            let f = if !a.leaves()
                && let Donor::Reservoir(b) = a.incoming(self.state)?
            {
                b.liquid_fraction
            } else {
                work.trace(next, a)
            };
            let amount = dt * a.rate.abs();
            parts.add(if a.leaves() { -amount } else { amount }, f);
            scale += amount;
        }
        let value = if work.implicit(&workspace.mass_defect, i) {
            work.get(next, i)
        } else {
            parts.fraction(i, roundoff(16, scale)?)?
        };
        let actual = phases(v1, value);
        let difference = scalar(
            (actual[0] - parts.volume[0])
                .abs()
                .max((actual[1] - parts.volume[1]).abs()),
        )?;
        let closure = if i < self.graph.n {
            workspace.residual[i].abs() / self.size(i)
        } else {
            fragment_error
        };
        let budget = roundoff(128, scale)? + closure;
        if difference > budget {
            return Err(Error::Balance {
                stage: "swept local phases",
                actual: difference,
                budget,
            });
        }
        Ok(Some((value, difference * self.size(i))))
    }
}

impl TransportWorkspace {
    pub(super) fn sweep_phases(
        &mut self,
        state: &State,
        next: &mut State,
        (dt, walls): (f64, super::Walls<'_>),
        (mut graph, mut work): (Graph<'_>, Work),
        report: &mut MovingTransportReport,
        mut cancel: impl FnMut() -> bool,
    ) -> Result<(), Error> {
        graph.reset_affected(&mut self.q);
        let mut labels = graph.parts.as_mut().and_then(|p| p.tag.take());
        let rows = Rows {
            state,
            dt,
            graph: &graph,
            q: &self.q,
            whole: self.whole_rows(),
        };
        rows.traces(
            next,
            &mut self.mass_defect,
            &mut work,
            report,
            walls,
            &mut cancel,
        )?;
        rows.mix(next, &self.mass_defect, &mut work, report, &mut cancel)?;
        rows.advance(next, self, &mut work, report, &mut cancel)?;
        // Use each directed gas transfer while individual openings and
        // throughflow flags are still available, before summing MAC rates.
        let ledger = if let Some(tag) = &mut self.gas_tag {
            let mut tracking = tag::Tracking::new(
                tag,
                labels.as_deref_mut(),
                &mut self.mass_defect,
                &self.residual,
                report,
            );
            Some(tracking.advance(&rows, next, &mut work, &mut cancel)?)
        } else {
            None
        };
        if let Some(parts) = &mut graph.parts {
            parts.tag = labels;
        }
        let donors = PhaseDonors {
            cells: state.liquid_fraction(),
            traces: Some(&next.velocity),
        };
        self.build_phase_mass_flux(state, donors)?;
        work.merge(&mut graph, state, next, self)?;
        if let (Some(tag), Some(ledger)) = (&mut self.gas_tag, ledger) {
            tag.finish(state, next, ledger)?;
        }
        Ok(())
    }

    pub(super) fn sweep_exchange(
        &self,
        state: &State,
        next: &State,
        sweep: &Sweep<'_>,
        report: &mut MovingTransportReport,
    ) -> Result<(), Error> {
        report.open_exchange = self.exchange_from(state, sweep.velocity, sweep.dt, |_| true)?;
        let before = swept_volumes(state)?;
        report.phase_volumes = swept_volumes(next)?;
        let domain = state.domain_volume();
        for (d, initial) in before.into_iter().enumerate() {
            let (net, moved) = net_open_volume(&report.open_exchange, d)?;
            let budget = roundoff(256, domain)?
                + phase::transfer_roundoff(16 * self.grid.cell_len(), moved)?;
            let actual = scalar(report.phase_volumes[d] - initial - net)?.abs();
            report.phase_errors_m3[d] = actual;
            report.phase_budgets_m3[d] = budget;
            if actual > budget {
                return Err(Error::Balance {
                    stage: "swept phase volume",
                    actual,
                    budget,
                });
            }
        }
        Ok(())
    }
}

/// Volume of the liquid and the gas. Blocks of voxels can run on any thread.
fn swept_volumes(state: &State) -> Result<[f64; 2], Error> {
    let cut = state.cut_cell_geometry().ok_or(Error::GeometryMismatch)?;
    let mut parts = Vec::new();
    fold(
        state.geometry().cell_len(),
        &mut || false,
        || [phase::Total::default(), phase::Total::default()],
        |[liquid, gas], i| {
            let volume = cut.fluid_volumes()[i];
            if volume > 0. {
                let volume = volume * state.size(coordinate(state.geometry(), i));
                let fraction = state.liquid_fraction()[i];
                liquid.add(volume * fraction)?;
                gas.add(volume * (1. - fraction))?;
            }
            Ok(())
        },
        |part| {
            parts.push([part[0].value()?, part[1].value()?]);
            Ok(())
        },
    )?;
    let total = |phase: usize| checked(phase::phase_sum(parts.iter().map(|p| p[phase]))?);
    let out = [total(0)?, total(1)?];
    for (phase, total) in out.into_iter().enumerate() {
        // The volume of a tiny share must not vanish.
        if total == 0. {
            let left = |f: f64| if phase == 0 { f } else { 1. - f };
            let cells = cut.fluid_volumes().iter().zip(state.liquid_fraction());
            if cells.into_iter().any(|(&v, &f)| v > 0. && left(f) > 0.) {
                return Err(Error::ArithmeticFailure);
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_remainder_of_a_sum_counts_as_rounding() {
        let fraction = |terms: &[(f64, f64)]| {
            let mut sum = Inventory::new(1., terms[0].1);
            for &(amount, f) in &terms[1..] {
                sum.add(amount, f);
            }
            sum.fraction(0, 1e-15).unwrap()
        };
        // All water leaves but for the last bit.
        assert_eq!(fraction(&[(1., 0.3), (-0.3 + 1e-16, 1.), (0.3, 0.)]), 0.);
        assert_eq!(fraction(&[(1., 0.7), (-0.3 + 1e-16, 0.), (0.3, 1.)]), 1.);
        // Little water that really flows in stays, and so does a mixture.
        assert_eq!(fraction(&[(1., 0.), (1., 2e-16)]), 1e-16);
        assert_eq!(fraction(&[(1., 1e-16), (1., 1e-16)]), 1e-16);
        // Water that thins out in gas ends.
        assert_eq!(fraction(&[(1., 0.), (1., 1e-21)]), 0.);
        // A voxel can close with less than the rounding of both.
        let sum = Inventory {
            volume: [1e-20, 3e-20],
            gross: [1.; 2],
            uniform: None,
        };
        assert!((sum.fraction(0, 1e-15).unwrap() - 0.25).abs() < 1e-15);
    }
}
