//! Height-function normals for interfaces resolved by complete columns.
//! Heights and slopes are in unit-cell coordinates, like the PLIC fit.
use super::{Axis, State};

type Cell = [usize; 3];
const ROUND: f64 = 64. * f64::EPSILON;

/// Each sample must be accessible across a whole interior face. A
/// reservoir is an inflow condition and is never a height observation.
fn neighbor(state: &State, mut p: Cell, d: usize, high: bool) -> Option<Cell> {
    let grid = state.geometry();
    let n = grid.counts()[d];
    let axis = Axis::ALL[d];
    let mut face = p;
    face[d] = state
        .periodic
        .canonical_face(d, p[d] + usize::from(high), n);
    if !state.interior_face(axis, face) {
        return None;
    }
    if let Some(cut) = state.cut_cell_geometry() {
        let h = grid.spacing();
        let area = cut.open_areas(axis)[grid.face_unchecked(axis, face)];
        if area != h[(d + 1) % 3] * h[(d + 2) % 3] {
            return None;
        }
    }
    p[d] = if high {
        state.periodic.next(d, p[d], n)
    } else {
        state.periodic.previous(d, p[d], n)
    };
    Some(p)
}

fn sample(state: &State, p: Cell) -> Option<f64> {
    let grid = state.geometry();
    let i = grid.cell_unchecked(p);
    if state.wet_volume(i) != grid.cell_volume()
        || state
            .cut_cell_geometry()
            .is_some_and(|cut| cut.has_split_cell(i))
    {
        return None;
    }
    Some(state.liquid_fraction()[i])
}

struct Column<'a> {
    state: &'a State,
    axis: usize,
    gas_high: bool,
    radius: usize,
}

impl Column<'_> {
    // Subtract the completely filled cells on the liquid side to keep
    // the same origin even if the columns end at different distances.
    // The tolerance only terminates the search. It changes no fractions.
    fn height(&self, p: Cell) -> Option<f64> {
        let f = sample(self.state, p)?;
        let mut value = f;
        for water in [false, true] {
            let target = f64::from(water);
            let mut q = p;
            let mut distance = (f - target).abs();
            for _ in 0..self.radius {
                if distance <= ROUND {
                    break;
                }
                q = neighbor(self.state, q, self.axis, water != self.gas_high)?;
                let delta = sample(self.state, q)? - target;
                if delta.abs() > distance + ROUND {
                    return None;
                }
                value += delta;
                distance = delta.abs();
            }
            if distance > ROUND {
                return None;
            }
        }
        Some(value)
    }
}

/// A column integral gives the mean interface position for a graph.
/// Centered differences therefore recover the exact slope of a plane
/// even when individual cell fractions saturate. Keep the local gradient
/// for a folded, truncated or unresolved column.
pub(super) fn normal(state: &State, p: Cell, gradient: [f64; 3]) -> Option<[f64; 3]> {
    if gradient.iter().filter(|&&v| v != 0.).count() < 2 {
        return None;
    }
    let d = (0..3).max_by(|&a, &b| gradient[a].abs().total_cmp(&gradient[b].abs()))?;
    let counts = state.geometry().counts();
    // Inspect at most four cells on either side without reusing a
    // periodic sample. Require room for a stencil on both sides.
    let radius = ((counts[d] - 1) / 2).min(4);
    if radius < 2 {
        return None;
    }
    let column = Column {
        state,
        axis: d,
        gas_high: gradient[d] > 0.,
        radius,
    };
    let center = column.height(p)?;
    let mut normal = [0.; 3];
    normal[d] = gradient[d].signum();
    for t in 0..3 {
        // A repeated span has zero slope, including at its slip endcaps.
        if d == t || gradient[t] == 0. {
            continue;
        }
        if counts[t] < 3 {
            return None;
        }
        let low = column.height(neighbor(state, p, t, false)?)?;
        let high = column.height(neighbor(state, p, t, true)?)?;
        if (low - center).abs() > 1. + ROUND || (high - center).abs() > 1. + ROUND {
            return None;
        }
        normal[t] = 0.5 * (low - high);
    }
    Some(normal)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GridGeometry, SolidMask, solid_mask::OccupiedSolid, voxel_material::MaterialPair};

    const LIMIT: usize = 8 << 20;

    fn slope(center: Cell, reversed: bool, blocked: bool) -> State {
        let grid = GridGeometry::new([8; 3], [0.125, 0.25, 0.375], [0.; 3]).unwrap();
        // The column depth at the three Y positions is -1/4, 1/4
        // and 3/4 measured from the low X face of the central cell.
        // The plane hits cell edges, so the volume integral is linear
        // within each intersected cell.
        let mut f: [f64; 512] = std::array::from_fn(|i| {
            let dx = (i % 8) as f64 - center[0] as f64;
            let dy = ((i / 8 + 12 - center[1]) % 8) as f64 - 4.;
            let a = (0.25 - dx + 0.5 * dy).clamp(0., 1.);
            if reversed { 1. - a } else { a }
        });
        let solid = blocked.then(|| {
            let q = [2, 2, center[2]];
            f[grid.cell_unchecked(q)] = 0.;
            OccupiedSolid::Mask(SolidMask::from_cells(&grid, [q]).unwrap())
        });
        State::new_with_solid(
            grid,
            MaterialPair::water_air(),
            &f,
            [false, true, false],
            solid,
            LIMIT,
        )
        .unwrap()
    }

    #[test]
    fn recover_plane_slope_at_the_periodic_seam_and_slip_endcaps() {
        for p in [[3, 3, 4], [3, 0, 0], [3, 7, 7]] {
            for reversed in [false, true] {
                let state = slope(p, reversed, false);
                let sign = if reversed { -1. } else { 1. };
                let (g, film) = super::super::normal(
                    &state,
                    p,
                    if reversed { 0.75 } else { 0.25 },
                    Default::default(),
                );
                assert!(!film);
                assert_eq!(g, [sign, -0.75 * sign, 0.]);
                assert_eq!(normal(&state, p, g), Some([sign, -0.5 * sign, 0.]));
            }
        }
    }

    #[test]
    fn omit_truncated_blocked_and_folded_columns() {
        let g = [1., -0.75, 0.];
        let p = [0, 3, 4];
        assert_eq!(normal(&slope(p, false, false), p, g), None);
        let p = [3, 3, 4];
        assert_eq!(normal(&slope(p, false, true), p, g), None);
        let mut folded = slope(p, false, false);
        let i = folded.geometry().cell_unchecked([1, 2, 4]);
        folded.liquid_fraction[i] = 0.5;
        assert_eq!(normal(&folded, p, g), None);
    }
}
