//! Unsplit, bounded PLIC face traces for sealed full-volume Cartesian cells.
//! A donor supplies one trace per outgoing face. The same traces reach the
//! receiving cells and the mixture mass flux used to transport momentum.
use super::{COURANT_LIMIT, VoxelMaterialError as Error, VoxelMaterialState as State, coordinate};
use crate::Axis;

struct Plane {
    normal: [f64; 3],
    offset: f64,
    gas: bool,
}

impl Plane {
    // Work in unit cell coordinates, reflected into the positive octant.
    // Fit the smaller phase to avoid subtracting nearly equal volumes.
    fn fit(mut normal: [f64; 3], water: f64) -> Option<Self> {
        let scale = normal.into_iter().map(f64::abs).fold(0., f64::max);
        if scale == 0. {
            return None;
        }
        let gas = water > 0.5;
        let target = if gas { 1. - water } else { water };
        normal = normal.map(|n| if gas { -n / scale } else { n / scale });
        let [a, b, c] = sorted(normal.map(f64::abs));
        let linear = target * c + 0.5 * (a + b);
        let offset = if linear >= a + b {
            linear
        } else if target <= (a / b) * (a / c) / 6. {
            // Split the product if a small tetrahedron would underflow.
            let cube = 6. * target * a * b * c;
            if cube.is_normal() {
                cube.cbrt()
            } else {
                target.cbrt() * a.cbrt() * (6. * b * c).cbrt()
            }
        } else if target <= lower_volume(a, b, c, b) {
            // Solve (s-a/2)^2 = 2bc V - a²/12. A fixed number of
            // bisections from 1 cannot resolve very thin wedges.
            let length = (2. * b * c).sqrt() * target.sqrt();
            let ratio = a / length;
            0.5 * a + length * (1. - ratio * ratio / 12.).sqrt()
        } else {
            let (mut lo, mut hi) = (b, (a + b).min(0.5 * (a + b + c)));
            for _ in 0..48 {
                let mid = 0.5 * (lo + hi);
                if lower_volume(a, b, c, mid) < target {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            0.5 * (lo + hi)
        };
        Some(Self {
            normal,
            offset,
            gas,
        })
    }

    fn swept(&self, d: usize, high: bool, width: f64) -> f64 {
        let mut span = self.normal.map(f64::abs);
        let mut offset = self.offset;
        if high == (self.normal[d] > 0.) {
            offset -= (1. - width) * span[d];
        }
        span[d] *= width;
        let [a, b, c] = sorted(span);
        let far = a + b + c - offset;
        let part = if offset <= far {
            lower_volume(a, b, c, offset)
        } else {
            1. - lower_volume(a, b, c, far)
        };
        if self.gas { 1. - part } else { part }
    }
}

fn sorted([mut a, mut b, mut c]: [f64; 3]) -> [f64; 3] {
    if a > b {
        std::mem::swap(&mut a, &mut b);
    }
    if b > c {
        std::mem::swap(&mut b, &mut c);
    }
    if a > b {
        std::mem::swap(&mut a, &mut b);
    }
    [a, b, c]
}

// Volume of ax+by+cz <= s in the unit cube, 0 <= a <= b <= c,
// s <= (a+b+c)/2. Integrate the piecewise quadratic section in x.
// The first two branches include the 1D and 2D degeneracies.
fn lower_volume(a: f64, b: f64, c: f64, s: f64) -> f64 {
    if s <= 0. {
        return 0.;
    }
    if s >= a + b {
        return (s - 0.5 * (a + b)) / c;
    }
    if s <= a {
        return (s / a) * (s / b) * (s / c) / 6.;
    }
    if s <= b {
        return ((s / b) * ((s - a) / c) + (a / b) * (a / c) / 3.) * 0.5;
    }
    // Here a > 0, b < s < a+b. Split where the section crosses c and b.
    let x = ((s - c) / a).max(0.);
    let y = (s - b) / a;
    let base = (s - a) / b;
    let ratio = b / c;
    let head = if x > 0. {
        let top = (b + c - s) / b;
        x * (1. - ratio * (1. + top + top * top) / 6.)
    } else {
        0.
    };
    let middle = (y - x) * 0.5 * (s.min(c) / c);
    let tail = (1. - y) * ratio * (1. + base + base * base) / 6.;
    head + middle + tail
}

fn normal(state: &State, p: [usize; 3], f: f64) -> [f64; 3] {
    let grid = state.geometry();
    std::array::from_fn(|d| {
        let sample = |i: usize| {
            let mut neighbor = p;
            neighbor[d] = i;
            (!state.solid_cell(neighbor))
                .then(|| state.liquid_fraction()[grid.cell_unchecked(neighbor)])
        };
        let low = p[d].checked_sub(1).and_then(sample);
        let high = (p[d] + 1 < grid.counts()[d])
            .then(|| p[d] + 1)
            .and_then(sample);
        match (low, high) {
            (Some(l), Some(h)) => l - h,
            (Some(l), None) => 2. * (l - f),
            (None, Some(h)) => 2. * (f - h),
            (None, None) => 0.,
        }
    })
}

// Outgoing slabs on different axes may overlap. Limit their combined
// correction so each phase exports at most half its old volume. The
// corresponding mass bound also holds for the half-sums at dual faces.
// Incoming traces in [0,1] can only add to each remaining phase.
pub(super) fn reconstruct(
    state: &State,
    q: &[Vec<f64>; 3],
    dt: f64,
    traces: &mut [Vec<f64>; 3],
    mut cancel: impl FnMut() -> bool,
) -> Result<(), Error> {
    let grid = state.geometry();
    let v = grid.cell_volume();
    for (cell, &f) in state.liquid_fraction().iter().enumerate() {
        if cell % 1024 == 0 && cancel() {
            return Err(Error::Cancelled);
        }
        let p = coordinate(grid, cell);
        if state.solid_cell(p) {
            continue;
        }
        let plane = if f > 0. && f < 1. {
            Plane::fit(normal(state, p, f), f)
        } else {
            None
        };
        let mut incoming = 0.;
        let mut outgoing = 0.;
        let mut correction = 0.;
        let mut faces = [(0, 0, 0.); 6];
        let mut count = 0;
        for axis in Axis::ALL {
            let d = axis.index();
            for high in [false, true] {
                let mut face = p;
                face[d] += usize::from(high);
                let index = grid.face_unchecked(axis, face);
                let flux = q[d][index];
                if flux == 0. {
                    continue;
                }
                let c = super::divide(super::multiply(dt, flux.abs())?, v)?;
                if (flux > 0.) != high {
                    incoming += c;
                    continue;
                }
                outgoing += c;
                if outgoing > COURANT_LIMIT {
                    return Err(Error::Courant {
                        actual: outgoing,
                        limit: COURANT_LIMIT,
                    });
                }
                let trace = plane.as_ref().map_or(f, |plane| plane.swept(d, high, c));
                correction += c * (trace - f);
                faces[count] = (d, index, trace);
                count += 1;
            }
        }
        if incoming > COURANT_LIMIT {
            return Err(Error::Courant {
                actual: incoming,
                limit: COURANT_LIMIT,
            });
        }
        let reserve = (COURANT_LIMIT - outgoing) * if correction > 0. { f } else { 1. - f };
        let limit = reserve * (1. - 64. * f64::EPSILON);
        let scale = if correction.abs() > limit {
            limit / correction.abs()
        } else {
            1.
        };
        for &(d, index, trace) in &faces[..count] {
            let value = if scale == 1. {
                trace
            } else {
                f + scale * (trace - f)
            };
            if !(0.0..=1.).contains(&value) {
                return Err(Error::InvalidFraction { cell });
            }
            traces[d][index] = value;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axis_wedge_and_tetrahedron_have_known_slab_fractions() {
        let slab = Plane::fit([-1., 0., 0.], 0.125).unwrap();
        assert_eq!(slab.swept(0, true, 0.25), 0.5);
        assert_eq!(slab.swept(0, false, 0.25), 0.);
        assert_eq!(slab.swept(2, false, 0.25), 0.125);
        // x + y <= 1 has average height 7/8 over the first quarter.
        let wedge = Plane::fit([1., 1., 0.], 0.5).unwrap();
        assert!((wedge.swept(0, false, 0.25) - 0.875).abs() < 1e-13);
        // x + y + z <= 1 has volume 1/6. The cap above z = 1/2
        // has 1/8 of its volume and occupies 1/24 of the top slab.
        let tetra = Plane::fit([1.; 3], 1. / 6.).unwrap();
        assert!((tetra.swept(2, true, 0.5) - 1. / 24.).abs() < 1e-13);
        // Subtract the three truncated corners for a non-tetrahedral cut.
        let s: f64 = 1.375;
        let expected = (s.powi(3) - 3. * (s - 1.).powi(3)) / 6.;
        assert!((lower_volume(1., 1., 1., s) - expected).abs() < 1e-14);
    }

    #[test]
    fn a_thin_wedge_retains_its_volume_even_below_machine_epsilon() {
        for f in [1e-30, 1e-130, 1e-290] {
            let plane = Plane::fit([1., 1., 0.], f).unwrap();
            assert!((plane.swept(1, false, 0.25) / f - 4.).abs() < 1e-13);
            assert_eq!(plane.swept(1, true, 0.25), 0.);
        }
    }

    #[test]
    fn reflected_halfspaces_and_adjacent_slabs_partition_the_cube() {
        assert!(Plane::fit([0.; 3], 0.5).is_none());
        for n in [
            [1., 0., 0.],
            [-0.2, 1., 0.],
            [0.3, -0.7, 0.9],
            [-1., 1., -1.],
            [1e-16, 1., 0.2],
        ] {
            for f in [0.0001, 0.01, 0.125, 0.45, 0.5, 0.875, 0.9999] {
                let liquid = Plane::fit(n, f).unwrap();
                let gas = Plane::fit(n.map(|v| -v), 1. - f).unwrap();
                for d in 0..3 {
                    for c in [0.03125, 0.25, 0.37, 0.5] {
                        let low = liquid.swept(d, false, c);
                        let high = liquid.swept(d, true, 1. - c);
                        assert!((0.0..=1.).contains(&low) && (0.0..=1.).contains(&high));
                        assert!(
                            (low * c + high * (1. - c) - f).abs() < 1e-13,
                            "{n:?} {f} {d} {c}"
                        );
                        assert!((low + gas.swept(d, false, c) - 1.).abs() < 1e-12);
                    }
                }
            }
        }
    }
}
