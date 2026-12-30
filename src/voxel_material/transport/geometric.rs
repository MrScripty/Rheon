//! Unsplit, bounded PLIC face traces for the wet part of Cartesian cells.
//! A donor supplies one trace per outgoing face. The same traces reach the
//! receiving cells and the mixture mass flux used to transport momentum.
pub(super) mod contact;
mod cut;
#[cfg(test)]
mod deformation_tests;
mod export;
mod height;
mod visible;
mod wall;
pub(crate) use cut::PressureLayer;
pub(super) use export::Export;
pub(crate) use wall::WallPlanes;

use super::{COURANT_LIMIT, VoxelMaterialError as Error, VoxelMaterialState as State, coordinate};
use crate::voxel_material::moving::fragments::Fragments;
use crate::{Axis, cut_cell::MAX_PARTS};
use visible::Visible;

struct Plane {
    normal: [f64; 3],
    offset: f64,
    gas: bool,
}

enum Interface<'a> {
    Full(Plane),
    Cut(cut::Interface<'a>),
}

impl<'a> Interface<'a> {
    // Return the minority plane in unreflected, local lattice units.
    fn coefficients(&self) -> ([f64; 3], f64, bool) {
        match self {
            Self::Cut(cut) => cut.coefficients(),
            Self::Full(p) => {
                let shift = p.normal.iter().map(|n| n.min(0.)).sum::<f64>();
                (p.normal, p.offset + shift, p.gas)
            }
        }
    }

    fn fit(
        state: &'a State,
        p: [usize; 3],
        wet: f64,
        f: f64,
        wall: Option<wall::Orientation<'_>>,
        strain: [f64; 3],
        visible: Visible<'_>,
    ) -> Result<Option<Self>, Error> {
        if f == 0. || f == 1. {
            return Ok(None);
        }
        let (mut n, wall_film) = normal(state, p, f, visible);
        if !wall_film && let Some(slope) = height::normal(state, p, n) {
            n = slope;
        }
        if wall_film && let Some(plane) = wall {
            n = plane.deform(n, strain);
        } else if state.cut_cell_geometry().is_some() {
            n = cut::corrected_normal(state, p, n, visible)?;
        }
        if wet == state.geometry().cell_volume() {
            Ok(Plane::fit(n, f).map(Self::Full))
        } else {
            Ok(cut::fit(state, p, n, f)?.map(Self::Cut))
        }
    }

    fn normal(&self) -> [f64; 3] {
        match self {
            Self::Full(p) => p.normal,
            Self::Cut(p) => p.coefficients().0,
        }
    }

    fn swept(&self, d: usize, high: bool, c: f64, travel: [f64; 3]) -> Result<f64, Error> {
        match self {
            Self::Full(plane) => Ok(plane.face_average(d, high, c, travel)),
            Self::Cut(plane) => plane.face_average(d, high, c, travel),
        }
    }
}

// A harmonic mean of the two through-flow speeds is exact for uniform
// translation and approaches zero at a wall. Opposed face velocities
// contribute to strain alone.
pub(super) fn through([low, high]: [f64; 2]) -> f64 {
    if low == 0. || high == 0. || low.is_sign_positive() != high.is_sign_positive() {
        return 0.;
    }
    let small = low.abs().min(high.abs());
    let large = low.abs().max(high.abs());
    (2. * small / (1. + small / large)).copysign(high)
}

// A previously connected cell needs separate inventories when its next
// pose splits. Intersect the same plane with every part and assign the
// roundoff remainder to the largest one. This remap never averages
// across a wall in a cell that was already split.
pub(in crate::voxel_material) fn partition_fraction(
    state: &State,
    parts: &crate::cut_cell::fragments::FragmentGeometry,
    i: usize,
    previous: Option<&Fragments>,
) -> Result<[f64; MAX_PARTS], Error> {
    let c = &parts.cells()[i];
    let f = state.liquid_fraction()[c.cell];
    let homogeneous = || c.volume_m3.map(|v| if v == 0. { 0. } else { f });
    if c.volume_m3.iter().filter(|&&v| v > 0.).count() < 2 || f == 0. || f == 1. {
        return Ok(homogeneous());
    }
    let grid = state.geometry();
    let pos = coordinate(grid, c.cell);
    let wet = state.wet_volume(c.cell);
    if let Some(prior) = previous
        && let Some(amounts) = contact::partition(state, parts, i, prior)
    {
        return partition_plane(c.volume_m3, wet, f, f > 0.5, grid.cell_volume(), |part| {
            Ok(amounts[part])
        });
    }
    let visible = Visible::new(c.cell, previous);
    let (n, offset, gas) = match Interface::fit(state, pos, wet, f, None, [0.; 3], visible)? {
        None => return Ok(homogeneous()),
        Some(plane) => plane.coefficients(),
    };
    let h = grid.spacing();
    let normal = std::array::from_fn(|d| n[d] / h[d]);
    let offset = offset
        + (0..3)
            .map(|d| normal[d] * (grid.origin()[d] + pos[d] as f64 * h[d]))
            .sum::<f64>();
    partition_plane(c.volume_m3, wet, f, gas, grid.cell_volume(), |part| {
        parts
            .plane_volume_m3(c.cell, part, normal, offset)
            .map_err(Error::MovingGeometry)
    })
}

/// Assign each subvolume its geometrically reconstructed share of the
/// minority phase. The largest subvolume absorbs inversion roundoff.
/// Remaining capacity bounds keep both phases locally nonnegative.
pub(in crate::voxel_material) fn partition_plane(
    volumes: [f64; MAX_PARTS],
    wet: f64,
    f: f64,
    gas: bool,
    scale: f64,
    mut clip: impl FnMut(usize) -> Result<f64, Error>,
) -> Result<[f64; MAX_PARTS], Error> {
    let mut order = std::array::from_fn::<_, MAX_PARTS, _>(|i| i);
    order.sort_unstable_by(|&a, &b| volumes[a].total_cmp(&volumes[b]).then(b.cmp(&a)));
    let target = if gas { 1. - f } else { f };
    let mut left = target * volumes.iter().sum::<f64>();
    let mut result = [0.; MAX_PARTS];
    for (j, &part) in order.iter().enumerate() {
        let volume = volumes[part];
        if volume == 0. {
            continue;
        }
        let mass = if j + 1 == MAX_PARTS {
            left
        } else {
            let capacity = order[j + 1..].iter().map(|&k| volumes[k]).sum::<f64>();
            clip(part)?
                .min(left)
                .min(volume)
                .max(left - capacity)
                .max(0.)
        };
        let value = (mass / volume).clamp(0., 1.);
        result[part] = if gas { 1. - value } else { value };
        left -= mass;
    }
    let error = (volumes
        .into_iter()
        .zip(result)
        .map(|(v, a)| v * a)
        .sum::<f64>()
        - wet * f)
        .abs();
    let budget = super::roundoff(4096, scale)?;
    if !error.is_finite() || error > budget {
        return Err(Error::Balance {
            stage: "partitioned phase",
            actual: error,
            budget,
        });
    }
    Ok(result)
}

pub(super) struct MovingPlane<'a> {
    plane: Option<Interface<'a>>,
    travel: [f64; 3],
    fraction: f64,
}

#[derive(Clone, Copy)]
pub(super) struct PatchPlane {
    pub n: [f64; 3],
    pub k: f64,
    pub gas: bool,
    pub travel: [f64; 3],
}

impl MovingPlane<'_> {
    pub fn patch_plane(&self) -> Option<PatchPlane> {
        let (n, k, gas) = self.plane.as_ref()?.coefficients();
        Some(PatchPlane {
            n,
            k,
            gas,
            travel: self.travel,
        })
    }

    pub fn normal(&self) -> [f64; 3] {
        self.plane.as_ref().map_or([0.; 3], Interface::normal)
    }

    // A face initially closed may pass a finite slab as the solid
    // uncovers it. Use the swept volume to find that slab.
    pub fn trace(&self, axis: Axis, high: bool, c: f64) -> Result<f64, Error> {
        match &self.plane {
            Some(plane) if c > 0. => plane.swept(axis.index(), high, c, self.travel),
            _ => Ok(self.fraction),
        }
    }
}

pub(super) fn moving_plane<'a>(
    state: &'a State,
    cell: usize,
    new_volume: f64,
    amounts: [[f64; 2]; 3],
    old_parts: Option<&Fragments>,
) -> Result<MovingPlane<'a>, Error> {
    let f = state.liquid_fraction()[cell];
    let p = coordinate(state.geometry(), cell);
    let wet = state.wet_volume(cell);
    let visible = Visible::new(cell, old_parts);
    let plane = Interface::fit(state, p, wet, f, None, [0.; 3], visible)?;
    let travel = match &plane {
        Some(Interface::Full(_)) => amounts.map(|pair| through(pair.map(|v| v / wet))),
        Some(Interface::Cut(_)) => {
            // The opposing rates already include the changing openings.
            // Estimate the mean wet section from both poses. A small
            // sliver can exaggerate this transverse estimate, so bound
            // only the drift by the full-cell Courant limit.
            let volume = 0.5 * wet + 0.5 * new_volume;
            amounts
                .map(|pair| through(pair.map(|v| v / volume)).clamp(-COURANT_LIMIT, COURANT_LIMIT))
        }
        None => [0.; 3],
    };
    Ok(MovingPlane {
        plane,
        travel,
        fraction: f,
    })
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

    // In a Cartesian cell the fraction crossing a face is the average
    // over its two coordinates and time. Translating the plane backward
    // from that face by the local velocity creates another plane in the
    // unit cube. The time coefficient includes the transverse drift.
    fn face_average(&self, d: usize, high: bool, width: f64, travel: [f64; 3]) -> f64 {
        let a = (d + 1) % 3;
        let b = (d + 2) % 3;
        let drift = self.normal[a] * travel[a] + self.normal[b] * travel[b];
        if drift == 0. {
            return self.swept(d, high, width);
        }
        let mut span = self.normal.map(f64::abs);
        let signed = if high { width } else { -width };
        let advance = self.normal[d] * signed + drift;
        let edge = if high == (self.normal[d] > 0.) {
            span[d]
        } else {
            0.
        };
        // Time is reflected to make its coefficient nonnegative.
        let offset = (self.offset - edge) + advance.max(0.);
        span[d] = advance.abs();
        self.fraction(span, offset)
    }

    fn swept(&self, d: usize, high: bool, width: f64) -> f64 {
        let mut span = self.normal.map(f64::abs);
        let mut offset = self.offset;
        if high == (self.normal[d] > 0.) {
            offset -= (1. - width) * span[d];
        }
        span[d] *= width;
        self.fraction(span, offset)
    }

    fn fraction(&self, span: [f64; 3], offset: f64) -> f64 {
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

fn normal(state: &State, p: [usize; 3], f: f64, visible: Visible<'_>) -> ([f64; 3], bool) {
    let grid = state.geometry();
    // A connected sample on the other side of the midpoint resolves
    // the interface. Otherwise the gradient can be entirely one-sided.
    let mut resolved = f == 0.5;
    let mut wall_gradient = false;
    let n = std::array::from_fn(|d| {
        let mut wall = false;
        let mut sample = |high: bool| {
            let axis = Axis::ALL[d];
            let n = grid.counts()[d];
            let mut face = p;
            face[d] = state
                .periodic
                .canonical_face(d, p[d] + usize::from(high), n);
            // Interior here means an open connection to a fluid cell.
            // A pressure reservoir prescribes incoming material only.
            if !state.interior_face(axis, face) {
                wall |= state.open_face(axis, face).is_none();
                return None;
            }
            let mut neighbor = p;
            neighbor[d] = if high {
                state.periodic.next(d, p[d], n)
            } else {
                state.periodic.previous(d, p[d], n)
            };
            let i = grid.cell_unchecked(neighbor);
            let other = if let Some(patches) = visible.patches(i) {
                let Some(value) = patches.mean() else {
                    wall = true;
                    return None;
                };
                value
            } else {
                state.liquid_fraction()[i]
            };
            resolved |= (f < 0.5 && other >= 0.5) || (f > 0.5 && other <= 0.5);
            Some(other)
        };
        let component = match (sample(false), sample(true)) {
            (Some(l), Some(h)) => l - h,
            (Some(l), None) => 2. * (l - f),
            (None, Some(h)) => 2. * (f - h),
            (None, None) => 0.,
        };
        // A repeated span ending in a slip wall must give the same
        // traces at the ends as in every interior plane.
        wall_gradient |= wall && component != 0.;
        component
    });
    (n, wall_gradient && !resolved)
}

/// The traces that one cell gives to the faces it flows out of, as axis,
/// face and fraction. No other cell writes these faces.
#[derive(Default)]
struct DonorCell {
    faces: [(u8, usize, f64); 6],
    count: u8,
    wall: [f64; 3],
}

// Outgoing slabs on different axes may overlap. Limit their combined
// correction by the available phase volume. The single momentum update
// reserves half of each phase to bound the dual mass Courant number.
// With local momentum updates the entire phase inventory is available.
pub(super) fn reconstruct(
    state: &State,
    q: &[Vec<f64>; 3],
    dt: f64,
    traces: &mut [Vec<f64>; 3],
    history: &mut WallPlanes,
    subcycle_momentum: bool,
    mut cancel: impl FnMut() -> bool,
) -> Result<(), Error> {
    let grid = state.geometry();
    let find = |history: &WallPlanes, cell: usize| {
        let f = state.liquid_fraction()[cell];
        let p = coordinate(grid, cell);
        let mut result = DonorCell::default();
        if state.solid_cell(p) {
            return Ok(result);
        }
        let v = state.wet_volume(cell);
        let mut strain = [0.; 3];
        let mut travel = [0.; 3];
        let mut incoming = 0.;
        let mut pressure_entry: f64 = 0.;
        let mut outgoing = 0.;
        let mut correction = 0.;
        let mut faces = [(0, 0, false, 0., 0.); 6];
        let mut count = 0;
        for axis in Axis::ALL {
            let d = axis.index();
            let mut low: f64 = 0.;
            for high in [false, true] {
                let mut face = p;
                face[d] += usize::from(high);
                // The upwind cell can sit on the last plane. Deposit its
                // trace at the unique lower copy, then mirror it once.
                face[d] = state.periodic.canonical_face(d, face[d], grid.counts()[d]);
                let index = grid.face_unchecked(axis, face);
                let flux = q[d][index];
                if flux == 0. {
                    continue;
                }
                let c = super::divide(super::multiply(dt, flux.abs())?, v)?;
                if !high {
                    low = c.copysign(flux);
                } else if f != 0. && f != 1. {
                    travel[d] = through([low, c.copysign(flux)]);
                }
                let pressure = state
                    .open_face(axis, face)
                    .filter(|b| b.pressure().is_some());
                if (flux > 0.) != high {
                    incoming += c;
                    strain[d] -= c;
                    // The inner side of a pressure half-cell transports
                    // half the sum of the boundary and interior mass
                    // fluxes. Reserve the incoming contribution too.
                    // Each boundary velocity has its own half-cell.
                    if let Some(b) = pressure
                        && !subcycle_momentum
                    {
                        let fraction = match &state.outside {
                            Some(outside) => outside.at(d, high, face).0,
                            None => b.inflow().liquid_fraction,
                        };
                        let rho = state.materials.density(fraction);
                        let cost =
                            super::divide(super::multiply(c, rho)?, state.materials.density(f))?;
                        pressure_entry = pressure_entry.max(cost);
                    }
                    continue;
                }
                // At a pressure outlet the final normal velocity owns
                // half a cell but transports the entire boundary flux.
                // Count that exit twice in the export bound only. The
                // geometric sweep still uses the physical volume.
                let weight = if pressure.is_some() && !subcycle_momentum {
                    2. * c
                } else {
                    c
                };
                strain[d] += c;
                outgoing += weight;
                if outgoing > COURANT_LIMIT {
                    return Err(Error::Courant {
                        actual: outgoing,
                        limit: COURANT_LIMIT,
                    });
                }
                faces[count] = (d, index, high, c, weight);
                count += 1;
            }
        }
        let required = incoming.max(outgoing + pressure_entry);
        if required > COURANT_LIMIT {
            return Err(Error::Courant {
                actual: required,
                limit: COURANT_LIMIT,
            });
        }
        let wall = history.accepted(cell).map(|old| wall::Orientation {
            old,
            next: &mut result.wall,
        });
        let plane = Interface::fit(state, p, v, f, wall, strain, Visible::default())?;
        let mut traces = [0.; 6];
        for (trace_out, &(d, _, high, c, weight)) in traces.iter_mut().zip(&faces[..count]) {
            let trace = match &plane {
                Some(plane) => plane.swept(d, high, c, travel)?,
                None => f,
            };
            correction += weight * (trace - f);
            *trace_out = trace;
        }
        // An incoming trace can be pure gas or pure liquid. Reserve for
        // the larger of the two sums in case the closed rates differ by
        // roundoff. This bounds both the exported volume and F + ΔF.
        let available = if subcycle_momentum {
            1. - required
        } else {
            COURANT_LIMIT - (outgoing + pressure_entry)
        };
        let water = correction > 0.;
        let phase = if water { f } else { 1. - f };
        let reserve = available * phase;
        // Full discharge needs an absolute rounding allowance when the
        // reserve is subnormal. Only the outgoing correction is reduced.
        let limit = if subcycle_momentum {
            (reserve - super::phase::local_roundoff(reserve)?).max(0.)
        } else {
            reserve * (1. - 64. * f64::EPSILON)
        };
        let export = if subcycle_momentum && correction.abs() > limit && limit > 0. {
            Some(Export::fit(
                plane.as_ref().map_or([0.; 3], Interface::normal),
                water,
                outgoing * phase + limit,
                faces[..count]
                    .iter()
                    .zip(traces)
                    .map(|(&(d, _, _, c, _), trace)| (d, c, trace)),
            ))
        } else {
            None
        };
        for (out, (&(d, index, ..), trace)) in result
            .faces
            .iter_mut()
            .zip(faces[..count].iter().zip(traces))
        {
            let value = if let Some(export) = &export {
                export.trace(d, trace)
            } else if correction.abs() > limit {
                f + (limit / correction.abs()) * (trace - f)
            } else {
                trace
            };
            if !(0.0..=1.).contains(&value) {
                return Err(Error::InvalidFraction { cell });
            }
            *out = (d as u8, index, value);
        }
        result.count = count as u8;
        Ok(result)
    };
    super::super::ordered::in_order(
        &mut (&mut *traces, history),
        grid.cell_len(),
        &mut cancel,
        |(_, history), cell| find(history, cell),
        |(traces, history), cell, result| {
            history.set_candidate(cell, result.wall);
            for &(d, index, value) in &result.faces[..usize::from(result.count)] {
                traces[usize::from(d)][index] = value;
            }
            Ok(())
        },
    )?;
    for axis in Axis::ALL {
        state
            .periodic
            .copy_seam(grid, axis, &mut traces[axis.index()]);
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
    fn oblique_plane_uses_the_velocity_normal_to_the_interface() {
        // x + y <= 1 on the high X face covers y <= (u+v)t.
        // The exact face average is (u+v)/2 when 0 <= u+v <= 1.
        let wedge = Plane::fit([1., 1., 0.], 0.5).unwrap();
        let air = Plane::fit([-1., -1., 0.], 0.5).unwrap();
        for v in [-0.125, 0., 0.125, 0.25] {
            let travel = [0.125, v, 0.];
            let expected = 0.5 * (0.125 + v);
            assert_eq!(wedge.face_average(0, true, 0.125, travel), expected);
            assert_eq!(air.face_average(0, true, 0.125, travel), 1. - expected);
        }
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
