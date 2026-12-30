//! Momentum transport for whole rows of faces away from walls.
//!
//! The weights agree in every bit with [Dual], the speeds to rounding. A piece
//! of a row that holds anything unusual, such as an implicit neighbor, is left
//! to it.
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
    /// Offset of the neighbor and whether the ones at 2 and 1 exist.
    step: isize,
    beyond: bool,
    exists: bool,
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

    /// Links of `count` faces from `first` on to their neighbors along `b`,
    /// or of the neighbors below them to the faces themselves. Returns false
    /// if one needs the general way.
    #[inline(always)]
    fn links<const LIMITED: bool>(
        &self,
        (b, below): (usize, bool),
        [first, count]: [usize; 2],
        initial: &[f64],
        weights: &[f64],
        out: &mut Links,
    ) -> bool {
        let [low, high] = [&self.sides[2 * b], &self.sides[2 * b + 1]];
        let step = high.step;
        let base = (self.base[self.dual.axis.index()] + first) as isize;
        let base = if below { base - step } else { base };
        let flows = (if below { low } else { high }).flows;
        let [ja, jb] = flows.map(|offset| {
            let at = (self.base[b] + first) as isize + offset;
            slice(&self.dual.flux.j[b], at, count)
        });
        let dt = self.dual.dt;
        let sample = |values, k: isize| slice(values, base + k * step, count);
        let ([u0, u1], [w0, w1]) = (
            [0, 1].map(|k| sample(initial, k)),
            [0, 1].map(|k| sample(weights, k)),
        );
        let (speed, mass) = (&mut out.speed[..count], &mut out.mass[..count]);
        let mut bad = false;
        if !LIMITED {
            for i in 0..count {
                let flow = (0.5 * ja[i] + 0.5 * jb[i]) * dt;
                bad |= (w0[i] > 0.) | (w1[i] > 0.);
                speed[i] = if flow > 0. { u0[i] } else { u1[i] };
                mass[i] = flow;
            }
            return !bad;
        }
        let before = if below { low.beyond } else { low.exists };
        let after = if below { high.exists } else { high.beyond };
        // Without a value there is no slope.
        let far = |exists: bool, k: isize| {
            if exists {
                (sample(initial, k), sample(weights, k))
            } else {
                (&MISSING[..count], &NOTHING[..count])
            }
        };
        let ((um, wm), (u2, w2)) = (far(before, -1), far(after, 2));
        let [s0, s1] = [0, 1].map(|k| sample(self.dual.shift, k));
        for i in 0..count {
            let flow = (0.5 * ja[i] + 0.5 * jb[i]) * dt;
            let up = flow > 0.;
            let pick = |a: f64, b: f64| if up { a } else { b };
            // Differences along the flow, seen from the donor.
            let jump = u1[i] - u0[i];
            let ahead = if up { jump } else { -jump };
            let behind = pick(u0[i] - um[i], u1[i] - u2[i]);
            let sign = 1f64.copysign(ahead);
            let (ahead, behind) = (ahead * sign, behind * sign);
            // Comparisons with a missing value fail.
            let limit = if ahead < behind { ahead } else { behind };
            let limit = if limit > 0. { limit } else { 0. };
            let slope = 0.25 * (ahead + behind);
            let slope = if slope < limit { slope } else { limit };
            let half = slope + sign * pick(s0[i], s1[i]);
            let half = if half > 0. { half } else { 0. };
            let donor = -pick(w0[i], w1[i]);
            let left = 1. - flow.abs() / donor;
            let most = limit * if left > 0. { left } else { 0. };
            let half = if half < most { half } else { most };
            speed[i] = pick(u0[i], u1[i]) + sign * half;
            mass[i] = flow;
            // The general way compares the densities of unequal masses.
            let same = |w: f64| (w == 0.) | similar(-w, donor);
            let even = same(pick(wm[i], w2[i])) & same(pick(w1[i], w0[i]));
            let sloped = (limit > 0.) & (flow != 0.) & (donor != 0.);
            bad |= (w0[i] > 0.) | (w1[i] > 0.) | (sloped & !even);
        }
        !bad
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
        if self.dual.limited {
            self.update_with::<true>(first, initial, weights, values)
        } else {
            self.update_with::<false>(first, initial, weights, values)
        }
    }

    fn update_with<const LIMITED: bool>(
        &self,
        first: usize,
        initial: &[f64],
        weights: &[f64],
        values: &mut [f64],
    ) -> bool {
        let count = values.len();
        let base = self.base[self.dual.axis.index()] + first;
        let u = &initial[base..][..count];
        let own = &weights[base..][..count];
        let mut gain = [0.; LANES];
        let mut links = Links::default();
        // Each link along the row serves both of its faces.
        let piece = [first, count + 1];
        let mut plain = self.links::<LIMITED>((0, true), piece, initial, weights, &mut links);
        for i in 0..count {
            gain[i] = links.mass[i] * (links.speed[i] - u[i])
                - links.mass[i + 1] * (links.speed[i + 1] - u[i]);
        }
        for b in [1, 2] {
            for below in [true, false] {
                if !self.sides[2 * b + usize::from(!below)].exists {
                    continue;
                }
                let piece = [first, count];
                plain &= self.links::<LIMITED>((b, below), piece, initial, weights, &mut links);
                let sign = if below { 1. } else { -1. };
                for i in 0..count {
                    gain[i] += sign * links.mass[i] * (links.speed[i] - u[i]);
                }
            }
        }
        let mut odd = false;
        for i in 0..count {
            let speed = u[i] - gain[i] / own[i];
            // Smaller speeds have rules of their own.
            let size = speed.abs();
            odd |= (speed != 0.) & !((size >= 1e-140) & (size < f64::INFINITY));
            odd |= (speed == 0.) & (gain[i] != 0.) & (u[i] == 0.);
            odd |= !(own[i] < 0.);
            values[i] = speed;
        }
        plain & !odd
    }
}

/// Speeds of a neighbor that does not exist and its mass.
static MISSING: [f64; LANES + 1] = [f64::NAN; LANES + 1];
static NOTHING: [f64; LANES + 1] = [0.; LANES + 1];

/// Fluid in kg that passes from each face to the next one along an axis, and
/// the speed that it carries. Both faces use the same values, so no momentum
/// gets lost between them.
struct Links {
    mass: [f64; LANES + 1],
    speed: [f64; LANES + 1],
}

impl Default for Links {
    fn default() -> Self {
        Self {
            mass: NOTHING,
            speed: NOTHING,
        }
    }
}

fn slice(values: &[f64], first: isize, count: usize) -> &[f64] {
    &values[first as usize..][..count]
}
