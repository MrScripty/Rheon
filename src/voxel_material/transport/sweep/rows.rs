//! Momentum transport for whole rows of faces away from walls.
//!
//! Every value agrees in every bit with [Dual]. A piece of a row that holds
//! anything unusual, such as an implicit neighbor, is left to it.
use super::momentum::{Dual, dual_mass_of, similar};
use crate::voxel_material::moving_share;
use crate::voxel_material::{
    VoxelMaterialError as Error, VoxelMaterialState as State,
    regular::{Irregular, Run, merge},
    roundoff,
};
use crate::{Axis, CutCellGeometry};

pub(super) const LANES: usize = 64;
pub(super) type Lanes = [f64; LANES];
/// Mass that marks a missing neighbor.
const NONE: f64 = f64::NEG_INFINITY;

/// Faces that are regular in both states of a step.
pub(super) struct Regular {
    maps: [Irregular; 2],
    /// Ends of each axis without flow through them.
    closed: [[bool; 2]; 3],
}

impl Regular {
    pub fn new(
        state: &State,
        start: &CutCellGeometry,
        next: &State,
        end: &CutCellGeometry,
    ) -> Result<Self, Error> {
        Ok(Self {
            maps: [
                Irregular::new(state, start, None)?,
                Irregular::new(next, end, None)?,
            ],
            closed: state
                .open_boundaries()
                .0
                .map(|ends| ends.map(|end| end.is_none())),
        })
    }

    /// Runs of a row that need the general transport. The other faces have
    /// two neighbors on both sides along x. A neighbor that is missing across
    /// y or z lies behind a closed end.
    pub fn general(
        &self,
        axis: Axis,
        [j, k]: [usize; 2],
        dims: [usize; 3],
        scratch: &mut Vec<Run>,
        out: &mut Vec<Run>,
    ) {
        out.clear();
        let nx = dims[0];
        let ends = [(1, j), (2, k)].iter().any(|&(b, p)| {
            let normal = axis.index() == b;
            let [low, high] = self.closed[b];
            // Faces on the ends themselves do not move.
            let last = p + 1 == dims[b];
            (p == 0 && (normal || !low)) || (last && (normal || !high))
        });
        if ends || nx < 4 {
            out.push((0, nx));
            return;
        }
        for map in &self.maps {
            map.faces(axis, j, k, scratch);
            out.extend_from_slice(scratch);
        }
        out.extend([(0, 2), (nx - 2, nx)]);
        merge(out);
    }
}

/// Mass of all controls in a regular run, up to the size of each.
struct Mass {
    old: f64,
    new: f64,
    moving: f64,
    /// Density times voxel volume and allowed volume error.
    scale: f64,
    allowance: f64,
}

/// One side of a control.
struct Side {
    /// Axis across the side and its two mass flows, by offset from the face.
    normal: usize,
    flows: [isize; 2],
    /// Time step with the sign that makes an inflow positive.
    dt: f64,
    /// Offset of the neighbor and whether the ones at 2, 1 and -1 exist.
    step: isize,
    beyond: bool,
    exists: bool,
    behind: bool,
}

pub(super) struct Row<'a> {
    dual: &'a Dual<'a>,
    base: [usize; 3],
    sides: [Side; 6],
}

fn load(values: &[f64], base: usize, offset: isize, count: usize) -> Lanes {
    let first = (base as isize + offset) as usize;
    let mut out = [0.; LANES];
    out[..count].copy_from_slice(&values[first..first + count]);
    out
}

impl<'a> Row<'a> {
    pub fn new(dual: &'a Dual<'a>, p: [usize; 3]) -> Self {
        let grid = dual.state.geometry();
        let d = dual.axis.index();
        let stride = |a: usize, along: usize| -> isize {
            let [nx, ny, _] = grid.face_counts(Axis::ALL[a]);
            [1, nx, nx * ny][along] as isize
        };
        let dims = grid.face_counts(dual.axis);
        let sides = std::array::from_fn(|i| {
            let (b, high) = (i / 2, i % 2 == 1);
            let flows = match (b == d, high) {
                (true, false) => [-stride(b, b), 0],
                (true, true) => [0, stride(b, b)],
                (false, false) => [-stride(b, d), 0],
                (false, true) => [stride(b, b) - stride(b, d), stride(b, b)],
            };
            let room = [p[b], dims[b] - 1 - p[b]];
            // General runs end two faces before the ends along x.
            let room = if b == 0 { [2, 2] } else { room };
            Side {
                normal: b,
                flows,
                dt: if high { -dual.dt } else { dual.dt },
                step: if high { stride(d, b) } else { -stride(d, b) },
                beyond: room[usize::from(high)] >= 2,
                exists: room[usize::from(high)] >= 1,
                behind: room[usize::from(!high)] >= 1,
            }
        });
        Self {
            dual,
            base: [0, 1, 2].map(|a| grid.face_unchecked(Axis::ALL[a], p)),
            sides,
        }
    }

    /// Inflow through one side in kg. Returns false for a flow so small that
    /// the general transport rejects it.
    #[inline(always)]
    fn flow(&self, side: &Side, first: usize, count: usize) -> (Lanes, bool) {
        let j = &self.dual.flux.j[side.normal];
        let base = self.base[side.normal] + first;
        let [a, b] = side.flows.map(|offset| load(j, base, offset, count));
        let mut out = [0.; LANES];
        let mut plain = true;
        for i in 0..count {
            let rate = 0.5 * a[i] + 0.5 * b[i];
            let mass = rate * side.dt;
            plain &= (rate == 0.) | ((mass.abs() >= f64::MIN_POSITIVE) & mass.is_finite());
            plain &= (rate == 0.) | (rate.abs() >= f64::MIN_POSITIVE);
            out[i] = mass;
        }
        (out, plain)
    }

    fn mass(&self, next: &State, p: [usize; 3], max_volume_error_m3: f64) -> Mass {
        let state = self.dual.state;
        let old = dual_mass_of(state, self.dual.axis, p, |_| 1.);
        let materials = state.materials;
        let rho = materials.liquid().density().max(materials.gas().density());
        Mass {
            old,
            new: dual_mass_of(next, self.dual.axis, p, |_| 1.),
            moving: old * moving_share(&[state, next], self.dual.axis, p),
            scale: rho * state.geometry().cell_volume(),
            allowance: rho * max_volume_error_m3,
        }
    }

    /// Sizes of up to [LANES] controls of a row.
    fn sizes(&self, [x, j, k]: [usize; 3], count: usize) -> Lanes {
        let mut out = [1.; LANES];
        if let Some(stretch) = &self.dual.state.stretch {
            let d = self.dual.axis.index();
            for (i, size) in out[..count].iter_mut().enumerate() {
                *size = stretch.dual(d, [x + i, j, k]);
            }
        }
        out
    }

    /// Weights of a run that starts at `p`, where the row starts. Returns the
    /// largest mass error, or None for a piece that needs the general way.
    pub fn weights(
        &self,
        next: &State,
        p: [usize; 3],
        max_volume_error_m3: f64,
        weights: &mut [f64],
        mut general: impl FnMut(usize, &mut [f64]) -> Result<(), Error>,
    ) -> Result<f64, Error> {
        let mass = self.mass(next, p, max_volume_error_m3);
        // Smallest budget of any control in the run.
        let budget = roundoff(512, mass.scale + mass.old + mass.new)? + mass.allowance;
        let mut largest = 0f64;
        for (k, weights) in weights.chunks_mut(LANES).enumerate() {
            let first = k * LANES;
            let count = weights.len();
            let mut plain = mass.old.is_normal() && mass.new.is_normal();
            let mut incoming = [0.; LANES];
            let mut outgoing = [0.; LANES];
            for side in self.sides.iter().filter(|side| side.exists) {
                let (flow, ok) = self.flow(side, first, count);
                plain &= ok;
                for i in 0..count {
                    incoming[i] += flow[i].max(0.);
                    outgoing[i] += (-flow[i]).max(0.);
                }
            }
            let sizes = self.sizes([p[0] + first, p[1], p[2]], count);
            let mut found = [0.; LANES];
            let mut error = 0f64;
            for i in 0..count {
                let change = sizes[i] * (mass.new - mass.old) + (outgoing[i] - incoming[i]);
                error = error.max(change.abs());
                let moving = sizes[i] * mass.moving;
                let kept = moving - outgoing[i] + incoming[i];
                plain &= (outgoing[i] <= 0.5 * moving) & (kept >= f64::MIN_POSITIVE);
                plain &= (change == 0.) | (change.abs() >= f64::MIN_POSITIVE);
                found[i] = -kept;
            }
            if plain && error <= budget {
                weights.copy_from_slice(&found[..count]);
                largest = largest.max(error);
            } else {
                general(first, weights)?;
            }
        }
        Ok(largest)
    }

    /// New speeds of a piece of at most [LANES] explicit controls. Returns
    /// false, possibly with wrong speeds, if it needs the general way.
    pub fn update(
        &self,
        first: usize,
        initial: &[f64],
        weights: &[f64],
        values: &mut [f64],
    ) -> bool {
        let count = values.len();
        let base = self.base[self.dual.axis.index()] + first;
        let sample = |values, offset| load(values, base, offset, count);
        let u = sample(initial, 0);
        let own = sample(weights, 0).map(|w| -w);
        let mut plain = own[..count].iter().all(|&m| m > 0.);
        let mut delta = [0.; LANES];
        for side in self.sides.iter().filter(|side| side.exists) {
            let (flow, ok) = self.flow(side, first, count);
            plain &= ok;
            let next = sample(initial, side.step);
            let next_mass = sample(weights, side.step).map(|w| -w);
            // Speeds that implicit neighbors export are not known here.
            plain &= next_mass[..count].iter().all(|&m| m >= 0.);
            if !self.dual.limited {
                for i in 0..count {
                    let gain = flow[i] * (next[i] - u[i]);
                    delta[i] += if flow[i] > 0. { gain } else { 0. };
                }
                continue;
            }
            let far = |exists: bool, offset: isize| {
                if exists {
                    let mass = sample(weights, offset).map(|w| -w);
                    (sample(initial, offset), mass)
                } else {
                    ([0.; LANES], [NONE; LANES])
                }
            };
            let (beyond, beyond_mass) = far(side.beyond, 2 * side.step);
            let (behind, behind_mass) = far(side.behind, -side.step);
            let shift = [0, side.step].map(|offset| sample(self.dual.shift, offset));
            for i in 0..count {
                let enters = flow[i] > 0.;
                // Fluid leaves the donor for the receiver. The one before the
                // donor gives the slope.
                let pick = |a: f64, b: f64| if enters { a } else { b };
                let donor = pick(next[i], u[i]);
                let donor_mass = pick(next_mass[i], own[i]);
                let ahead = pick(u[i], next[i]) - donor;
                let ahead_mass = pick(own[i], next_mass[i]);
                let back = donor - pick(beyond[i], behind[i]);
                let back_mass = pick(beyond_mass[i], behind_mass[i]);
                let limit = back.abs().min(ahead.abs());
                let slope = (0.25 * (back + ahead).abs()).min(limit);
                let shift = pick(shift[1][i], shift[0][i]);
                let half = slope + if ahead > 0. { shift } else { -shift };
                let most = limit * (1. - flow[i].abs() / donor_mass).max(0.);
                let half = half.max(0.).min(most).copysign(ahead);
                let sloped = (donor_mass > 0.) & (back * ahead > 0.) & (back_mass != NONE);
                // The general way compares the densities of unequal masses.
                let same = |m: f64| (m == 0.) | similar(m, donor_mass);
                plain &= !sloped | (flow[i] == 0.) | (same(back_mass) & same(ahead_mass));
                let half = if sloped { half } else { 0. };
                let gain = flow[i] * if enters { donor + half - u[i] } else { half };
                delta[i] += if flow[i] != 0. { gain } else { 0. };
            }
        }
        for i in 0..count {
            let speed = u[i] + delta[i] / own[i];
            // Smaller speeds have rules of their own.
            plain &= (speed == 0.) | ((speed.abs() >= 1e-140) & speed.is_finite());
            plain &= (speed != 0.) | (delta[i] == 0.) | (u[i] != 0.);
            values[i] = speed;
        }
        plain
    }
}
