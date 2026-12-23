//! A level interface beside a solid can have different liquid fractions
//! on each side of an open face. Compare the measured fractions to the
//! volumes under one common plane on the actual wet portions.
mod head;
use super::super::Visible;
use super::{Axis, Columns, Error, Point, Result, State, fit};
pub(crate) use head::PressureLayer;

const ROUND_OFF: f64 = 4096. * f64::EPSILON;
type Cell = [usize; 3];

fn neighbor(state: &State, p: Cell, d: usize, high: bool) -> Option<Cell> {
    let mut q = p;
    let n = state.geometry().counts()[d];
    q[d] = state
        .periodic
        .canonical_face(d, p[d] + usize::from(high), n);
    if !state.interior_face(Axis::ALL[d], q) {
        return None;
    }
    q[d] = if high {
        state.periodic.next(d, p[d], n)
    } else {
        state.periodic.previous(d, p[d], n)
    };
    Some(q)
}
fn fraction(state: &State, p: Cell) -> f64 {
    state.liquid_fraction()[state.geometry().cell_unchecked(p)]
}
fn volume(state: &State, p: Cell) -> f64 {
    state.wet_volume(state.geometry().cell_unchecked(p)) / state.geometry().cell_volume()
}

struct Layer {
    d: usize,
    high: bool,
}

impl Layer {
    // Height from the liquid side of the unit cell. A gas fit
    // represents the complementary slab from the opposite side.
    fn depth(&self, state: &State, p: Cell) -> Result<f64> {
        let f = fraction(state, p);
        if volume(state, p) == 1. || f == 0. || f == 1. {
            return Ok(f);
        }
        let mut n = [0.; 3];
        n[self.d] = if self.high { -1. } else { 1. };
        let plane = fit(state, p, n, f)?.ok_or(Error::ArithmeticFailure)?;
        let depth = plane.offset + f64::from(plane.normal[self.d] < 0.);
        Ok((if plane.gas { 1. - depth } else { depth }).clamp(0., 1.))
    }
    // Liquid volume in full-cell units, including the solid exclusion.
    fn projected(&self, state: &State, p: Cell, u: f64) -> Result<f64> {
        let wet = volume(state, p);
        if wet == 1. || u == 0. || u == 1. {
            return Ok(wet * u);
        }
        let cut = state
            .cut_cell_geometry()
            .ok_or(Error::IncompatibleSolidGeometry)?;
        let columns = Columns::new(cut, p, self.d, self.high)?;
        Ok((u * columns.wet(u, None)?).min(wet))
    }
    // Every visible axial neighbor must be pure on the expected side.
    // A closed wall may hide one neighbor. Require at least one witness.
    fn resolved(&self, state: &State, p: Cell) -> bool {
        // PressureLayer excludes fragmented meshes at construction.
        self.resolved_in(state, p, Visible::default())
    }

    fn resolved_in(&self, state: &State, p: Cell, visible: Visible<'_>) -> bool {
        let mut count = 0;
        for high in [false, true] {
            if let Some(q) = neighbor(state, p, self.d, high) {
                let pure = |x: f64| (x - f64::from(high == self.high)).abs() <= ROUND_OFF;
                if let Some(patches) = visible.patches(state.geometry().cell_unchecked(q)) {
                    for s in patches.samples() {
                        if !pure(s.fraction) {
                            return false;
                        }
                        count += 1;
                    }
                } else {
                    if !pure(fraction(state, q)) {
                        return false;
                    }
                    count += 1;
                }
            }
        }
        count > 0
    }
}

pub(in crate::voxel_material::transport::geometric) fn corrected_normal(
    state: &State,
    p: Cell,
    n: Point,
    visible: Visible<'_>,
) -> Result<Point> {
    if n.iter().filter(|&&v| v != 0.).count() <= 1 {
        return Ok(n);
    }
    // In a wedge the blocked side can make the largest apparent
    // gradient transverse. Try the available directions in order.
    let mut axes = [0usize, 1, 2];
    axes.sort_unstable_by(|&i, &j| n[j].abs().total_cmp(&n[i].abs()));
    for &d in &axes {
        if n[d] == 0. {
            break;
        }
        let layer = Layer { d, high: n[d] < 0. };
        if layer.resolved_in(state, p, visible) {
            let adjusted = correct_direction(state, p, n, &layer, visible)?;
            if adjusted != n {
                return Ok(adjusted);
            }
        }
    }
    Ok(n)
}
// Take the centered or one-sided gradient of the residual instead of
// the raw fractions. Accept it only if the common height accounts for
// more of the neighboring liquid than a constant wet fraction does.
fn correct_direction(
    state: &State,
    p: Cell,
    n: Point,
    layer: &Layer,
    visible: Visible<'_>,
) -> Result<Point> {
    let d = layer.d;
    let f = fraction(state, p);
    let height = layer.depth(state, p)?;
    let mut before = 0.;
    let mut after = 0.;
    let mut compare = |wet: f64, observed: f64, predicted: f64| {
        let delta = observed * wet - predicted;
        let residual = if delta.abs() <= ROUND_OFF {
            0.
        } else {
            delta / wet
        };
        before += wet * (observed - f).powi(2);
        after += wet * residual.powi(2);
        residual
    };
    let mut corrected = n;
    let mut touches_cut = volume(state, p) != 1.;
    for (a, out) in corrected.iter_mut().enumerate() {
        if a == d {
            continue;
        }
        let mut count = 0;
        let mut gradient = 0.;
        for high in [false, true] {
            let Some(q) = neighbor(state, p, a, high) else {
                continue;
            };
            let grid = state.geometry();
            let cell = grid.cell_unchecked(q);
            let residual = if let Some(patches) = visible.patches(cell) {
                // A level plane can intersect different fractions of each
                // visible control. Compare each to its own wet volume, then
                // area-average the residual across this face.
                let mut normal = [0.; 3];
                normal[d] = if layer.high { -1. } else { 1. };
                let depth = if layer.high { 1. - height } else { height };
                let offset =
                    normal[d] * (grid.origin()[d] + (q[d] as f64 + depth) * grid.spacing()[d]);
                let mut sum = 0.;
                let mut open = false;
                for s in patches.samples() {
                    open = true;
                    let predicted = patches
                        .geometry
                        .plane_volume_m3(cell, s.part, normal, offset)
                        .map_err(Error::MovingGeometry)?;
                    sum += s.weight
                        * compare(
                            s.volume_m3 / grid.cell_volume(),
                            s.fraction,
                            predicted / grid.cell_volume(),
                        );
                }
                if !open {
                    continue;
                }
                touches_cut = true;
                sum
            } else {
                let wet = volume(state, q);
                touches_cut |= wet != 1.;
                compare(wet, fraction(state, q), layer.projected(state, q, height)?)
            };
            count += 1;
            gradient += if high { -residual } else { residual };
        }
        *out = if count == 1 { 2. * gradient } else { gradient };
    }
    Ok(if touches_cut && after < before {
        corrected
    } else {
        n
    })
}
