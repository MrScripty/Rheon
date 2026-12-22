//! Local momentum updates for a sharp geometric phase flux.
//!
//! A thin liquid layer can leave a cell completely while its volume
//! Courant number is small. Subdivide the staggered momentum transfer
//! only where its mass Courant number exceeds one half. Use a common
//! clock per component. A single speed integral on each donor supplies
//! both adjacent controls and any open-face impulse.
use super::{
    COURANT_LIMIT, MomentumFluxes, VoxelMaterialError as Error, VoxelMaterialState as State,
    check_limit, checked, divide, face_mass, lower_plane, momentum_product, multiply,
};
use crate::Axis;

type Result<T> = std::result::Result<T, Error>;

pub(crate) struct InterfaceFaces {
    marks: [Vec<u64>; 3],
    pub(super) steps: [usize; 3],
    pub(super) peak: [f64; 3],
}

impl InterfaceFaces {
    pub(crate) fn payload(grid: &crate::GridGeometry) -> Result<usize> {
        Axis::ALL.into_iter().try_fold(0usize, |total, a| {
            let words = grid.face_len(a).div_ceil(64);
            total
                .checked_add(words * size_of::<u64>())
                .ok_or(Error::CapacityOverflow)
        })
    }

    pub(crate) fn new(state: &State, used: usize, limit: usize) -> Result<Self> {
        let check = |bytes| {
            check_limit(
                used.checked_add(bytes).ok_or(Error::CapacityOverflow)?,
                limit,
            )
        };
        check(Self::payload(state.geometry())?)?;
        let mut marks = std::array::from_fn(|_| Vec::new());
        for a in Axis::ALL {
            let count = state.geometry().face_len(a).div_ceil(64);
            let words = &mut marks[a.index()];
            words
                .try_reserve_exact(count)
                .map_err(|_| Error::AllocationFailed)?;
            words.resize(count, 0);
        }
        let list = Self {
            marks,
            steps: [1; 3],
            peak: [0.; 3],
        };
        check(list.allocated_bytes())?;
        Ok(list)
    }

    pub(crate) fn allocated_bytes(&self) -> usize {
        self.marks.iter().map(Vec::capacity).sum::<usize>() * size_of::<u64>()
    }

    fn mark(&mut self, d: usize, i: usize) {
        self.marks[d][i / 64] |= 1 << (i % 64);
    }

    pub(super) fn contains(&self, d: usize, i: usize) -> bool {
        self.marks[d][i / 64] & (1 << (i % 64)) != 0
    }

    pub(super) fn reset(&mut self, state: &State) {
        self.steps = [1; 3];
        self.peak = [0.; 3];
        let grid = state.geometry();
        for a in Axis::ALL {
            let d = a.index();
            self.marks[d].fill(0);
            // A pressure endpoint owns a half-cell and carries the entire
            // reservoir flux. Always check this asymmetric control.
            for (side, b) in state.open.0[d].into_iter().enumerate() {
                if b.is_some_and(|b| b.pressure().is_some()) {
                    for mut p in lower_plane(grid, d) {
                        p[d] = side * grid.counts()[d];
                        self.mark(d, grid.face_unchecked(a, p));
                    }
                }
            }
        }
    }

    // Each interior dual flux is the half-sum of two primal fluxes.
    // Its positive part is at most the half-sum of their positive parts.
    // A face therefore needs a second evaluation only if at least one of
    // its cells may exceed the bound. Final assembly still checks every
    // face and rejects an unmarked violation.
    pub(super) fn mark_cell(&mut self, state: &State, p: [usize; 3]) {
        let grid = state.geometry();
        for a in Axis::ALL {
            let d = a.index();
            let mut hi = p;
            hi[d] = state.periodic.canonical_face(d, p[d] + 1, grid.counts()[d]);
            self.mark(d, grid.face_unchecked(a, p));
            self.mark(d, grid.face_unchecked(a, hi));
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Schedule<'a> {
    Cut(usize),
    Interface(&'a InterfaceFaces),
}

fn selected(word: usize, mut mask: u64) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        if mask == 0 {
            return None;
        }
        let bit = mask.trailing_zeros();
        mask &= mask - 1;
        Some(word * 64 + bit as usize)
    })
}

fn indices(bits: &[u64]) -> impl Iterator<Item = usize> + '_ {
    bits.iter()
        .enumerate()
        .flat_map(|(word, &mask)| selected(word, mask))
}

// With mass flux fixed over the phase interval, interpolate the exact
// staggered masses in the remaining time fraction r. A thin draining
// layer needs shorter final increments. A heavy backflow into gas needs
// shorter initial increments. Re-evaluate both with the same mass rule.
const MAX: usize = 64;
fn mass(r: f64, initial: f64, end: f64) -> Result<f64> {
    checked(r * initial + (1. - r) * end)
}

fn position([nx, ny, _]: [usize; 3], i: usize) -> [usize; 3] {
    [i % nx, i / nx % ny, i / nx / ny]
}

impl MomentumFluxes<'_> {
    fn local_mass_out(&self, state: &State, axis: Axis, p: [usize; 3]) -> Result<f64> {
        let mut total = 0.;
        for normal in Axis::ALL {
            for upper in [false, true] {
                let j = self.dual_flux(state.periodic, axis, p, normal, upper)?;
                total = checked(total + (if upper { j } else { -j }).max(0.))?;
            }
        }
        Ok(total)
    }

    pub(super) fn interface_momentum(
        &self,
        faces: &mut InterfaceFaces,
        state: &State,
        fraction: &[f64],
        dt: f64,
        [current, mean, next]: [&mut [Vec<f64>; 3]; 3],
        cancel: &mut impl FnMut() -> bool,
    ) -> Result<usize> {
        for axis in Axis::ALL {
            let d = axis.index();
            let dims = self.grid.face_counts(axis);
            let active = &mut faces.marks[d];
            let mut rate = 0f64;
            mean[d].copy_from_slice(&state.velocity[d]);
            for (word, mask) in active.iter_mut().enumerate() {
                if word % 64 == 0 && cancel() {
                    return Err(Error::Cancelled);
                }
                let candidates = std::mem::take(mask);
                for i in selected(word, candidates) {
                    let p = position(dims, i);
                    if !state.face_active(axis, p) {
                        continue;
                    }
                    let out = multiply(dt, self.local_mass_out(state, axis, p)?)?;
                    let initial = face_mass(state, state.liquid_fraction(), axis, p)?;
                    let number = divide(out, initial)?;
                    if number > COURANT_LIMIT {
                        rate = rate.max(number);
                        *mask |= 1 << (i % 64);
                    }
                }
            }
            if rate == 0. {
                continue;
            }
            current[d].copy_from_slice(&state.velocity[d]);
            let mut r = 1.;
            let mut steps = 0;
            while r > 0. {
                if steps == MAX {
                    return Err(Error::Courant {
                        actual: multiply(r, rate)?,
                        limit: COURANT_LIMIT,
                    });
                }
                steps += 1;
                // Leave headroom for representation of the two endpoints.
                let remaining = if multiply(r, rate)? <= COURANT_LIMIT {
                    0.
                } else {
                    checked(r - divide(0.49, rate)?)?
                };
                if remaining == r || remaining < 0. {
                    return Err(Error::ArithmeticFailure);
                }
                rate = 0.;
                let width = r - remaining;
                let subdt = multiply(width, dt)?;
                for (slot, i) in indices(active).enumerate() {
                    if slot % 1024 == 0 && cancel() {
                        return Err(Error::Cancelled);
                    }
                    let p = position(dims, i);
                    let old = face_mass(state, state.liquid_fraction(), axis, p)?;
                    let end = face_mass(state, fraction, axis, p)?;
                    let mut net = 0.;
                    let mut out = 0.;
                    for b in Axis::ALL {
                        for upper in [false, true] {
                            let flux = self.dual_flux(state.periodic, axis, p, b, upper)?;
                            if flux == 0. {
                                continue;
                            }
                            let donor =
                                self.momentum_donor(state, axis, p, (b, upper), flux, &current[d]);
                            let signed = if upper { flux } else { -flux };
                            out = checked(out + signed.max(0.))?;
                            let transfer = momentum_product(signed, donor)?;
                            net = super::super::finite(net + transfer)?;
                        }
                    }
                    let start_mass = mass(r, old, end)?;
                    let end_mass = mass(remaining, old, end)?;
                    let c = divide(multiply(subdt, out)?, start_mass)?;
                    if c > COURANT_LIMIT {
                        return Err(Error::Courant {
                            actual: c,
                            limit: COURANT_LIMIT,
                        });
                    }
                    faces.peak[d] = faces.peak[d].max(c);
                    rate = rate.max(divide(multiply(dt, out)?, end_mass)?);
                    let u = current[d][i];
                    let momentum =
                        checked(multiply(start_mass, u)? - momentum_product(subdt, net)?)?;
                    next[d][i] = divide(momentum, end_mass)?;
                    mean[d][i] = checked(mean[d][i] + width * (u - state.velocity[d][i]))?;
                }
                for i in indices(active) {
                    current[d][i] = next[d][i];
                }
                state.periodic.copy_seam(self.grid, axis, &mut current[d]);
                r = remaining;
            }
            faces.steps[d] = steps;
            state.periodic.copy_seam(self.grid, axis, &mut mean[d]);
        }
        Ok(faces.steps.into_iter().max().unwrap_or(1))
    }
}
