//! Pieces of rows in open fluid. They take the same operations in the same
//! order as the general functions, so every bit agrees. A value that the
//! checked arithmetic could refuse goes to the general function instead.
use super::{Error, Sweep, divide};
use crate::Axis;
use crate::voxel_material::{coordinate, ordered::in_rows, regular::same};
use std::ops::Range;

/// Items per vectorized piece of a row.
const LANES: usize = 32;
/// Repeat everything in the general way and compare.
const CHECK: bool = cfg!(test);

#[inline(always)]
fn normal(x: f64) -> bool {
    (f64::MIN_POSITIVE..=f64::MAX).contains(&x.abs())
}

/// What the checked arithmetic accepts as the result of a sum.
#[inline(always)]
fn allowed(x: f64) -> bool {
    (x == 0.) | normal(x)
}

/// Copy a part of a field. The remaining lanes repeat `rest`.
#[inline(always)]
fn load(values: &[f64], first: usize, count: usize, rest: f64) -> [f64; LANES] {
    let mut out = [rest; LANES];
    out[..count].copy_from_slice(&values[first..first + count]);
    out
}

/// Sizes along a row of faces for the flux per lattice area.
struct Sizes {
    /// Part of the distance across the face in the low voxel.
    share: [f64; LANES],
    area: [f64; LANES],
    gap: [f64; LANES],
}

impl Sweep<'_> {
    /// [Self::face_flow] for a piece of a row. With a `shift`, `rates` holds
    /// the volume uncovered lower in the line of each face on entry.
    pub(super) fn face_row(
        &self,
        axis: Axis,
        p: [usize; 3],
        shift: Option<f64>,
        pressure: Option<&[f64]>,
        rates: &mut [f64],
        values: &mut [f64],
    ) -> Result<(), Error> {
        let d = axis.index();
        let n = self.state.geometry().counts()[d];
        for (part, (rates, values)) in rates
            .chunks_mut(LANES)
            .zip(values.chunks_mut(LANES))
            .enumerate()
        {
            let mut q = p;
            q[0] += part * LANES;
            // The ends of the domain follow their own rules.
            let inside = if d == 0 {
                q[0] > 0 && q[0] + rates.len() <= n
            } else {
                (1..n).contains(&q[d])
            };
            let done =
                if inside && self.even_faces(axis, q, shift.is_some(), pressure, rates, values) {
                    [true; LANES]
                } else if inside {
                    self.open_faces(axis, q, shift.is_some(), pressure, rates, values)
                } else {
                    [false; LANES]
                };
            for (i, (rate, value)) in rates.iter_mut().zip(values).enumerate() {
                // Tests compare both ways.
                if done[i] && !CHECK {
                    continue;
                }
                let mut q = q;
                q[0] += i;
                // An open face has nothing uncovered below it.
                let below = if done[i] { 0. } else { *rate };
                let axial = shift
                    .filter(|_| q[d] != 0 && q[d] != n)
                    .map(|delta| (delta, below));
                if done[i] {
                    let general = self.face_flow(axis, q, axial, pressure, &mut || false)?;
                    let bits = general.map(f64::to_bits);
                    assert_eq!([*rate, *value].map(f64::to_bits), bits, "{axis:?} {q:?}");
                    continue;
                }
                [*rate, *value] = self.face_flow(axis, q, axial, pressure, &mut || false)?;
            }
        }
        Ok(())
    }

    /// Set a piece of open faces between voxels with the same contents. They
    /// all have the same weight. Returns false if the piece has to go another
    /// way.
    fn even_faces(
        &self,
        axis: Axis,
        p: [usize; 3],
        axial: bool,
        pressure: Option<&[f64]>,
        rates: &mut [f64],
        values: &mut [f64],
    ) -> bool {
        let grid = self.state.geometry();
        let d = axis.index();
        let count = rates.len();
        let face = grid.face_unchecked(axis, p);
        if self.state.stretch.is_some()
            || (axial && !same(rates, 0.))
            || self.apertures.as_ref().is_some_and(|crossing| {
                (face..face + count).any(|i| crossing.may_cross(axis, i, false))
            })
        {
            return false;
        }
        let h = grid.spacing();
        let full = h[(d + 1) % 3] * h[(d + 2) % 3];
        let [nx, ny, _] = grid.counts();
        let high = grid.cell_unchecked(p);
        let low = high - [1, nx, nx * ny][d];
        let faces = face..face + count;
        let [low, high] = [low, high].map(|first| first..first + count);
        let fractions = self.state.liquid_fraction();
        let fraction = fractions[high.start];
        let still = std::ptr::eq(self.old, self.next);
        let volumes = self.old.fluid_volumes();
        let wet = |cells: &Range<usize>| {
            volumes[cells.clone()]
                .iter()
                .fold(true, |wet, &v| wet & (v > 0.))
        };
        if !same(&self.old.open_areas(axis)[faces.clone()], full)
            || !(still || same(&self.next.open_areas(axis)[faces.clone()], full))
            || ![&low, &high]
                .into_iter()
                .all(|cells| wet(cells) && same(&fractions[cells.clone()], fraction))
        {
            return false;
        }
        let weight = self.state.materials().density(fraction) * h[d];
        if !normal(weight) {
            return false;
        }
        let speeds = &self.state.velocity[d][faces];
        let mut good = true;
        if let Some(pressure) = pressure {
            let (low, high) = (&pressure[low], &pressure[high]);
            for i in 0..count {
                let jump = low[i] - high[i];
                let push = self.dt * jump;
                let gain = push / weight;
                let speed = speeds[i] + gain;
                let rate = full * speed;
                good &= (normal(push) | (jump == 0.))
                    & (normal(gain) | (push == 0.))
                    & allowed(speed)
                    & (normal(rate) | (speed == 0.));
                values[i] = speed;
                rates[i] = rate;
            }
        } else {
            let value = full / weight;
            good &= normal(value);
            values.fill(value);
            for (rate, &speed) in rates.iter_mut().zip(speeds) {
                *rate = full * speed;
                good &= normal(*rate) | (speed == 0.);
            }
        }
        if !good && axial {
            // The general way expects what was uncovered below the faces.
            rates.fill(0.);
        }
        good
    }

    /// Set the faces of a piece that are open at both poses, with fluid on
    /// both sides, and tell which ones these are.
    fn open_faces(
        &self,
        axis: Axis,
        p: [usize; 3],
        axial: bool,
        pressure: Option<&[f64]>,
        rates: &mut [f64],
        values: &mut [f64],
    ) -> [bool; LANES] {
        let grid = self.state.geometry();
        let d = axis.index();
        let count = rates.len();
        let h = grid.spacing();
        let full = h[(d + 1) % 3] * h[(d + 2) % 3];
        let face = grid.face_unchecked(axis, p);
        let high = grid.cell_unchecked(p);
        let [nx, ny, _] = grid.counts();
        let low = high - [1, nx, nx * ny][d];

        let mut open = [false; LANES];
        let areas = [self.old, self.next].map(|c| load(c.open_areas(axis), face, count, 0.));
        let wet = [low, high].map(|c| load(self.old.fluid_volumes(), c, count, 0.));
        let uncovered = load(rates, 0, count, 0.);
        for i in 0..LANES {
            open[i] = (areas[0][i] == full)
                & (areas[1][i] == full)
                & (wet[0][i] > 0.)
                & (wet[1][i] > 0.)
                & (!axial | (uncovered[i] == 0.));
        }
        if let Some(crossing) = &self.apertures {
            for (i, open) in open[..count].iter_mut().enumerate() {
                *open &= !crossing.may_cross(axis, face + i, false);
            }
        }
        if !open.contains(&true) {
            return open;
        }

        let materials = self.state.materials();
        let fractions = [low, high].map(|c| load(self.state.liquid_fraction(), c, count, 0.));
        let mut speed = load(&self.state.velocity[d], face, count, 0.);
        let sizes = self.sizes(d, p, count);
        let mut weight = [0.; LANES];
        for i in 0..LANES {
            let [a, b] = [
                materials.density(fractions[0][i]),
                materials.density(fractions[1][i]),
            ];
            let share = sizes.share[i];
            let rho_h = (share * a + (1. - share) * b) * h[d];
            speed[i] *= sizes.area[i];
            weight[i] = rho_h * (sizes.gap[i] / sizes.area[i]);
            open[i] &= normal(rho_h) & normal(weight[i]);
        }
        let mut value = [0.; LANES];
        if let Some(pressure) = pressure {
            let ends = [low, high].map(|c| load(pressure, c, count, 0.));
            for i in 0..LANES {
                let jump = ends[0][i] - ends[1][i];
                let push = self.dt * jump;
                let gain = push / weight[i];
                speed[i] += gain;
                open[i] &= (normal(push) | (jump == 0.))
                    & (normal(gain) | (push == 0.))
                    & allowed(speed[i]);
            }
            value = speed;
        } else {
            for i in 0..LANES {
                value[i] = full / weight[i];
                open[i] &= normal(value[i]);
            }
        }
        for i in 0..LANES {
            let rate = full * speed[i];
            open[i] &= normal(rate) | (speed[i] == 0.);
            speed[i] = rate;
        }
        for (i, (rate, out)) in rates.iter_mut().zip(values).enumerate() {
            if open[i] {
                *rate = speed[i];
                *out = value[i];
            }
        }
        open
    }

    fn sizes(&self, d: usize, p: [usize; 3], count: usize) -> Sizes {
        let mut out = Sizes {
            share: [0.5; LANES],
            area: [1.; LANES],
            gap: [1.; LANES],
        };
        if let Some(stretch) = &self.state.stretch {
            for i in 0..count {
                let q = [p[0] + i, p[1], p[2]];
                out.share[i] = self.state.low_share(d, q[d] - 1, q[d]);
                out.area[i] = stretch.area(d, q);
                out.gap[i] = stretch.gap(d, q[d]);
            }
        }
        out
    }

    /// [Self::imbalance] of every voxel.
    pub(in crate::voxel_material::pressure) fn balances(
        &self,
        rates: &[Vec<f64>; 3],
        out: &mut [f64],
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<(), Error> {
        let grid = self.state.geometry();
        in_rows(
            grid.counts(),
            out,
            &mut vec![(); grid.cell_len()], // takes no memory
            cancelled,
            || (),
            |(), p, out, _| {
                let first = grid.cell_unchecked(p);
                for (part, out) in out.chunks_mut(LANES).enumerate() {
                    self.balance_piece(first + part * LANES, rates, out)?;
                }
                Ok(())
            },
            Ok,
        )
    }

    /// Largest imbalance over the wet volume of its voxel.
    pub(super) fn worst_balance(
        &self,
        rates: &[Vec<f64>; 3],
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<f64, Error> {
        let grid = self.state.geometry();
        let mut worst = 0f64;
        in_rows(
            grid.counts(),
            &mut vec![(); grid.cell_len()], // takes no memory
            &mut vec![(); grid.cell_len()],
            cancelled,
            || 0f64,
            |worst, p, row, _| {
                let first = grid.cell_unchecked(p);
                let mut net = [0.; LANES];
                for start in (0..row.len()).step_by(LANES) {
                    let net = &mut net[..LANES.min(row.len() - start)];
                    self.balance_piece(first + start, rates, net)?;
                    for (i, net) in net.iter().enumerate() {
                        let cell = first + start + i;
                        let (old, next) = self.volumes(cell);
                        let volume = old.max(next);
                        if volume > 0. {
                            let volume = volume * self.state.size(coordinate(grid, cell));
                            *worst = worst.max(divide(net.abs(), volume)?);
                        }
                    }
                }
                Ok(())
            },
            |part| {
                worst = worst.max(part);
                Ok(())
            },
        )?;
        Ok(worst)
    }

    /// The voxels from `first` on lie in one row.
    fn balance_piece(
        &self,
        first: usize,
        rates: &[Vec<f64>; 3],
        out: &mut [f64],
    ) -> Result<(), Error> {
        let grid = self.state.geometry();
        let p = coordinate(grid, first);
        let count = out.len();
        let mut good = [true; LANES];
        let mut total = [0.; LANES];
        let mut correction = [0.; LANES];
        // The compensated sum of [crate::voxel_material::sum].
        let mut add = |good: &mut [bool; LANES], term: &[f64; LANES]| {
            for i in 0..LANES {
                let next = total[i] + term[i];
                let error = if total[i].abs() >= term[i].abs() {
                    (total[i] - next) + term[i]
                } else {
                    (term[i] - next) + total[i]
                };
                correction[i] += error;
                total[i] = next;
                good[i] &=
                    allowed(term[i]) & allowed(next) & allowed(error) & allowed(correction[i]);
            }
        };
        for axis in Axis::ALL {
            let d = axis.index();
            let mut above = p;
            above[d] += 1;
            add(
                &mut good,
                &load(&rates[d], grid.face_unchecked(axis, p), count, 0.),
            );
            let leaving = load(&rates[d], grid.face_unchecked(axis, above), count, 0.);
            add(&mut good, &leaving.map(|q| -q));
        }
        let old = load(self.old.fluid_volumes(), first, count, 0.);
        let next = load(self.next.fluid_volumes(), first, count, 0.);
        let mut source = [0.; LANES];
        for i in 0..LANES {
            let change = old[i] - next[i];
            source[i] = change / self.dt;
            good[i] &= normal(source[i]) | (change == 0.);
        }
        add(&mut good, &source);
        for (i, out) in out.iter_mut().enumerate() {
            let sum = total[i] + correction[i];
            *out = if good[i] && allowed(sum) {
                if CHECK {
                    let general = self.imbalance(first + i, rates)?;
                    assert_eq!(sum.to_bits(), general.to_bits(), "voxel {}", first + i);
                }
                sum
            } else {
                self.imbalance(first + i, rates)?
            };
        }
        Ok(())
    }
}
