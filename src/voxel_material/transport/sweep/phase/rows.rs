//! Phase transport for whole rows of voxels that hold one fluid.
//!
//! The fluid that leaves such a voxel has its liquid fraction of zero or one.
//! Only the volume balance remains. Every value agrees in every bit with the
//! general rows, which receive all voxels that are unusual in any way.
use super::super::rows::{LANES, Lanes};
use super::{COURANT_LIMIT, Error, Graph, MovingTransportReport, Rows, State, Traces, roundoff};
use crate::Axis;
use crate::voxel_material::ordered::in_rows;

type Mask = [bool; LANES];

/// The six faces of a run of voxels, in the order of the general rows.
struct Sides<'a> {
    q: &'a Traces,
    /// First face of each side and whether it lies on an end of the domain.
    faces: [(usize, bool); 6],
}

impl<'a> Sides<'a> {
    fn new(state: &State, q: &'a Traces, [x, j, k]: [usize; 3]) -> Self {
        let grid = state.geometry();
        let counts = grid.counts();
        let faces = std::array::from_fn(|side| {
            let (d, high) = (side / 2, side % 2);
            let mut p = [x, j, k];
            p[d] += high;
            // The ends along x are single faces of the run.
            let end = d > 0 && p[d] == high * counts[d];
            (grid.face_unchecked(Axis::ALL[d], p), end)
        });
        Self { q, faces }
    }

    /// Values on one side of each voxel.
    fn rates(&self, side: usize, count: usize) -> &'a [f64] {
        &self.q[side / 2][self.faces[side].0..][..count]
    }
}

/// Voxels without patches that are full of one fluid in both poses.
fn one_fluid(
    graph: &Graph<'_>,
    first: usize,
    full: f64,
    volumes: [&[f64]; 2],
    fractions: &[f64],
) -> Mask {
    let count = fractions.len();
    let [old, new] = volumes.map(|v| &v[first..first + count]);
    let mut plain = [false; LANES];
    for i in 0..count {
        let f = fractions[i];
        plain[i] = (old[i] == full) & (new[i] == full) & ((f == 0.) | (f == 1.));
    }
    for i in graph.touched(first..first + count) {
        plain[i - first] = false;
    }
    plain
}

fn keep(rest: &mut Vec<usize>, first: usize, plain: &[bool]) -> Result<(), Error> {
    let left = plain.iter().filter(|&&p| !p).count();
    rest.try_reserve(left)
        .map_err(|_| Error::AllocationFailed)?;
    rest.extend(
        plain
            .iter()
            .enumerate()
            .filter_map(|(i, &p)| (!p).then_some(first + i)),
    );
    Ok(())
}

impl Rows<'_, '_> {
    /// [Self::step] of up to [LANES] voxels of a row.
    fn steps(&self, [x, j, k]: [usize; 3], count: usize) -> Lanes {
        let mut out = [self.dt; LANES];
        if let Some(stretch) = &self.state.stretch {
            let across = stretch.width(1, j) * stretch.width(2, k);
            let widths = &stretch.widths(0)[x..x + count];
            for (step, width) in out.iter_mut().zip(widths) {
                *step = self.dt / (width * across);
            }
        }
        out
    }

    /// Periodic axes would need faces across the seam.
    fn whole(&self) -> bool {
        self.whole && self.state.periodic.0 == [false; 3]
    }

    /// All nodes, for a transport without whole rows.
    fn every(&self) -> Result<Vec<usize>, Error> {
        let mut all = Vec::new();
        all.try_reserve_exact(self.graph.len())
            .map_err(|_| Error::AllocationFailed)?;
        all.extend(0..self.graph.len());
        Ok(all)
    }

    /// Set the trace on every face to the fraction of its donor, and check
    /// the Courant number of the voxels with one fluid. Returns the nodes
    /// that need their own traces. These replace the ones set here.
    pub(super) fn one_fluid_traces(
        &self,
        next: &mut State,
        flags: &mut [f64],
        report: &mut MovingTransportReport,
        cancel: &mut impl FnMut() -> bool,
    ) -> Result<Vec<usize>, Error> {
        if !self.whole() {
            return self.every();
        }
        let state = self.state;
        let grid = state.geometry();
        let counts = grid.counts();
        let fractions = state.liquid_fraction();
        for axis in Axis::ALL {
            let d = axis.index();
            let traces = &mut next.velocity[d];
            let mut none = vec![(); traces.len()]; // takes no memory
            in_rows(
                grid.face_counts(axis),
                traces,
                &mut none,
                cancel,
                || (),
                |(), p, traces, _| {
                    let rates = &self.q[d][grid.face_unchecked(axis, p)..][..traces.len()];
                    // Faces on an end only have the voxel inside.
                    let cells = |upper: bool| {
                        let mut p = p;
                        if d == 0 {
                            // Shorter than the row of faces by one.
                            p[0] = 0;
                            return &fractions[grid.cell_unchecked(p)..][..counts[0]];
                        }
                        p[d] = if upper {
                            p[d].min(counts[d] - 1)
                        } else {
                            p[d].saturating_sub(1)
                        };
                        &fractions[grid.cell_unchecked(p)..][..traces.len()]
                    };
                    let [below, above] = [cells(false), cells(true)];
                    if d == 0 {
                        for (i, (trace, &rate)) in traces.iter_mut().zip(rates).enumerate() {
                            let x = p[0] + i;
                            let donor = if rate > 0. {
                                x.saturating_sub(1)
                            } else {
                                x.min(counts[0] - 1)
                            };
                            *trace = below[donor];
                        }
                    } else {
                        for (((trace, &rate), &a), &b) in
                            traces.iter_mut().zip(rates).zip(below).zip(above)
                        {
                            *trace = if rate > 0. { a } else { b };
                        }
                    }
                    Ok(())
                },
                Ok,
            )?;
        }
        let full = grid.cell_volume();
        let [start, end] = [state, &*next].map(|s| s.cut_cell_geometry().cloned());
        let start = start.ok_or(Error::GeometryMismatch)?;
        let end = end.ok_or(Error::GeometryMismatch)?;
        let volumes = [start.fluid_volumes(), end.fluid_volumes()];
        let flags = &mut flags[..self.graph.n];
        let limit = full * (1. - 64. * f64::EPSILON);
        let mut rest = Vec::new();
        in_rows(
            counts,
            &mut next.liquid_fraction,
            flags,
            cancel,
            || (0f64, Vec::new()),
            |(largest, rest), p, fresh, flags| {
                fresh.fill(0.);
                flags.fill(0.);
                let row = grid.cell_unchecked(p);
                for start in (0..fresh.len()).step_by(LANES) {
                    let count = LANES.min(fresh.len() - start);
                    let first = row + start;
                    let own = &fractions[first..first + count];
                    let mut plain = one_fluid(self.graph, first, full, volumes, own);
                    let sides = Sides::new(state, self.q, [p[0] + start, p[1], p[2]]);
                    let steps = self.steps([p[0] + start, p[1], p[2]], count);
                    let mut outgoing: Lanes = [0.; LANES];
                    let mut incoming: Lanes = [0.; LANES];
                    for side in 0..6 {
                        let high = side % 2 == 1;
                        for (i, &rate) in sides.rates(side, count).iter().enumerate() {
                            let amount = (steps[i] * rate).abs();
                            let leaves = (rate > 0.) == high;
                            outgoing[i] += if leaves { amount } else { 0. };
                            incoming[i] += if leaves { 0. } else { amount };
                        }
                    }
                    for i in 0..count {
                        let c = outgoing[i].max(incoming[i]) / full;
                        plain[i] &= (c <= COURANT_LIMIT) & (outgoing[i] < limit);
                        *largest = largest.max(if plain[i] { c } else { 0. });
                    }
                    keep(rest, first, &plain[..count])?;
                }
                Ok(())
            },
            |(largest, part)| {
                report.volume_courant = report.volume_courant.max(largest);
                rest.try_reserve(part.len())
                    .map_err(|_| Error::AllocationFailed)?;
                rest.extend(part);
                Ok(())
            },
        )?;
        self.with_fragments(rest)
    }

    fn with_fragments(&self, mut rest: Vec<usize>) -> Result<Vec<usize>, Error> {
        let extra = self.graph.n..self.graph.len();
        rest.try_reserve(extra.len())
            .map_err(|_| Error::AllocationFailed)?;
        rest.extend(extra);
        Ok(rest)
    }

    /// Check the volume of explicit voxels that keep their one fluid. Returns
    /// the other nodes and the largest error in m³ of those checked here.
    pub(super) fn one_fluid_balance(
        &self,
        next: &mut State,
        flags: &[f64],
        residual: &[f64],
        cancel: &mut impl FnMut() -> bool,
    ) -> Result<(Vec<usize>, f64), Error> {
        if !self.whole() {
            return Ok((self.every()?, 0.));
        }
        let state = self.state;
        let grid = state.geometry();
        let counts = grid.counts();
        let fractions = state.liquid_fraction();
        let full = grid.cell_volume();
        let [start, end] = [state, &*next].map(|s| s.cut_cell_geometry().cloned());
        let start = start.ok_or(Error::GeometryMismatch)?;
        let end = end.ok_or(Error::GeometryMismatch)?;
        let volumes = [start.fluid_volumes(), end.fluid_volumes()];
        // Smallest budget of any full voxel.
        let budget = roundoff(128, full + full)?;
        let traces = &next.velocity;
        let mut rest = Vec::new();
        let mut largest = 0f64;
        let mut none = vec![(); grid.cell_len()]; // takes no memory
        in_rows(
            counts,
            &mut next.liquid_fraction,
            &mut none,
            cancel,
            || (0f64, Vec::new()),
            |(largest, rest), p, fresh, _| {
                let row = grid.cell_unchecked(p);
                for start in (0..fresh.len()).step_by(LANES) {
                    let count = LANES.min(fresh.len() - start);
                    let first = row + start;
                    let x = p[0] + start;
                    let own = &fractions[first..first + count];
                    let mut plain = one_fluid(self.graph, first, full, volumes, own);
                    let at = [x, p[1], p[2]];
                    let sides = Sides::new(state, self.q, at);
                    let carried = Sides::new(state, traces, at);
                    let steps = self.steps(at, count);
                    let mut volume: Lanes = [full; LANES];
                    for side in 0..6 {
                        let high = side % 2 == 1;
                        let rates = sides.rates(side, count);
                        let carried = carried.rates(side, count);
                        let end = sides.faces[side].1;
                        for i in 0..count {
                            let rate = rates[i];
                            let leaves = (rate > 0.) == high;
                            let amount = steps[i] * rate.abs();
                            volume[i] += if leaves { -amount } else { amount };
                            // A reservoir supplies what enters at an end.
                            let known = (carried[i] == own[i]) & (leaves | !end);
                            plain[i] &= (rate == 0.) | known;
                        }
                    }
                    if x == 0 {
                        plain[0] &= sides.rates(0, 1)[0] <= 0.;
                    }
                    if x + count == counts[0] {
                        plain[count - 1] &= sides.rates(1, count)[count - 1] >= 0.;
                    }
                    let flags = &flags[first..first + count];
                    let residual = &residual[first..first + count];
                    for i in 0..count {
                        let error = (full - volume[i]).abs();
                        let share = steps[i] / self.dt;
                        plain[i] &= (flags[i] == 0.)
                            & (volume[i] > 0.)
                            & (error <= budget + residual[i].abs() * share);
                        *largest = largest.max(if plain[i] { error / share } else { 0. });
                        // Implicit voxels hold their solution here.
                        let fresh = &mut fresh[start + i];
                        *fresh = if plain[i] { own[i] } else { *fresh };
                    }
                    keep(rest, first, &plain[..count])?;
                }
                Ok(())
            },
            |(part, left)| {
                largest = largest.max(part);
                rest.try_reserve(left.len())
                    .map_err(|_| Error::AllocationFailed)?;
                rest.extend(left);
                Ok(())
            },
        )?;
        Ok((self.with_fragments(rest)?, largest))
    }
}
