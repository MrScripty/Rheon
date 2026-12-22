//! Reconstruct a front terminating on the flat end of an extrusion.
//! Inside the wall length each opening carries its own column. Beyond
//! the end plane the fluid is connected. A single tilted plane cannot
//! in general represent this intersection.
use super::{Axis, Fragments, MAX_PARTS, State, Visible, coordinate};
use crate::cut_cell::fragments::FragmentGeometry;

const ROUND: f64 = 4096. * f64::EPSILON;
type Cell = [usize; 3];

pub(in crate::voxel_material::transport) struct Front {
    /// Distances from the low and high faces, in cell widths.
    pub depth: [f64; 2],
    /// Area-weighted phase on each side of the end plane.
    pub water: [f64; 2],
    adjacent: [usize; 2],
}

fn adjacent(state: &State, p: Cell, axis: Axis, high: bool) -> Option<usize> {
    let mut face = p;
    let mut q = p;
    let d = axis.index();
    face[d] += usize::from(high);
    q[d] = if high { p[d] + 1 } else { p[d].checked_sub(1)? };
    let other = state.geometry().cell_index(q)?;
    state.interior_face(axis, face).then_some(other)
}

fn pure(f: f64) -> Option<f64> {
    (f.min(1. - f) <= ROUND).then_some(f)
}

impl Front {
    fn sections(
        state: &State,
        previous: Option<&Fragments>,
        cell: usize,
        axis: Axis,
    ) -> Option<Self> {
        let p = coordinate(state.geometry(), cell);
        let adjacent = [
            adjacent(state, p, axis, false)?,
            adjacent(state, p, axis, true)?,
        ];
        let mut water = [0.; 2];
        let visible = Visible::new(cell, previous);
        for (side, &other) in adjacent.iter().enumerate() {
            water[side] = if let Some(patches) = visible.patches(other) {
                for sample in patches.samples() {
                    pure(sample.fraction)?;
                }
                patches.mean()?
            } else {
                pure(state.liquid_fraction()[other])?
            };
        }
        Some(Self {
            depth: [0.; 2],
            water,
            adjacent,
        })
    }

    fn at_cap(
        state: &State,
        previous: Option<&Fragments>,
        cell: usize,
        axis: Axis,
    ) -> Option<Self> {
        let cut = state.cut_cell_geometry()?;
        let grid = state.geometry();
        let wet = state.wet_volume(cell);
        if wet == grid.cell_volume() || wet == 0. || cut.has_split_cell(cell) {
            return None;
        }
        let mut front = Self::sections(state, previous, cell, axis)?;
        let d = axis.index();
        let mut p = coordinate(grid, cell);
        let area = cut.open_areas(axis);
        let low = area[grid.face_unchecked(axis, p)];
        p[d] += 1;
        let high = area[grid.face_unchecked(axis, p)];
        let side = usize::from(high < low);
        let depth = cut.extrusion_depth(cell, axis, side == 1, low.min(high))?;
        front.depth[side] = depth;
        front.depth[1 - side] = 1. - depth;
        // The witness on the open side must be one undivided phase.
        pure(front.water[1 - side])?;
        let predicted = grid.spacing()[d]
            * (front.water[0] * front.depth[0] * low + front.water[1] * front.depth[1] * high);
        let measured = state.liquid_fraction()[cell] * wet;
        ((measured - predicted).abs() <= ROUND * wet).then_some(front)
    }

    pub(in crate::voxel_material::transport) fn fit(
        state: &State,
        previous: Option<&Fragments>,
        cell: usize,
        axis: Axis,
    ) -> Option<Self> {
        let grid = state.geometry();
        if state.wet_volume(cell) != grid.cell_volume() {
            return Self::at_cap(state, previous, cell, axis);
        }
        // Interior rows of a wide opening share the contact plane only
        // if every visible transverse column agrees and at least one
        // actual cap supplies its position.
        let mut front = Self::sections(state, previous, cell, axis)?;
        let [lo, hi] = front.water;
        if (lo - hi).abs() < 1. - 2. * ROUND {
            return None;
        }
        let f = state.liquid_fraction()[cell];
        let p = coordinate(grid, cell);
        let mut witnessed = false;
        for t in Axis::ALL {
            if t == axis {
                continue;
            }
            for high in [false, true] {
                let Some(q) = adjacent(state, p, t, high) else {
                    continue;
                };
                if state.wet_volume(q) == grid.cell_volume() {
                    if (state.liquid_fraction()[q] - f).abs() > ROUND {
                        return None;
                    }
                    continue;
                }
                let cap = Self::at_cap(state, previous, q, axis)?;
                if (lo * cap.depth[0] + hi * cap.depth[1] - f).abs() > ROUND {
                    return None;
                }
                front.depth = cap.depth;
                witnessed = true;
            }
        }
        witnessed.then_some(front)
    }
}

// Before an end crosses a grid plane, the next pose can require separate
// controls in a currently connected voxel. Integrate each control's own
// patch on both faces and verify that the two prisms fill that control.
pub(super) fn partition(
    state: &State,
    parts: &FragmentGeometry,
    index: usize,
    prior: &Fragments,
) -> Option<[f64; MAX_PARTS]> {
    let cell = &parts.cells()[index];
    let axis_and_front = Axis::ALL.into_iter().find_map(|axis| {
        Front::at_cap(state, Some(prior), cell.cell, axis).map(|front| (axis, front))
    });
    let (axis, front) = axis_and_front?;
    let gas = state.liquid_fraction()[cell.cell] > 0.5;
    let mut volume = [0.; MAX_PARTS];
    let mut phase = [0.; MAX_PARTS];
    for (side, &other) in front.adjacent.iter().enumerate() {
        let lo = other.min(cell.cell);
        let hi = other.max(cell.cell);
        let row = if parts.cut().has_split_cell(other) {
            let i = parts
                .cells()
                .binary_search_by_key(&other, |c| c.cell)
                .ok()?;
            let j = prior
                .geometry
                .cells()
                .binary_search_by_key(&other, |c| c.cell)
                .ok()?;
            if !parts.same_partition(i, &prior.geometry, j) {
                return None;
            }
            Some(j)
        } else {
            None
        };
        for id in parts.face_owners(lo, hi) {
            let patch = parts.faces()[id];
            if patch.low.cell != lo || patch.high.cell != hi || patch.area_m2 == 0. {
                continue;
            }
            let [local, far] = if side == 0 {
                [patch.high, patch.low]
            } else {
                [patch.low, patch.high]
            };
            let f = row.map_or(state.liquid_fraction()[other], |i| {
                prior.fraction[i][far.part]
            });
            let v = patch.area_m2 * state.geometry().spacing()[axis.index()] * front.depth[side];
            volume[local.part] += v;
            phase[local.part] += v * if gas { 1. - f } else { f };
        }
    }
    volume
        .iter()
        .zip(cell.volume_m3)
        .all(|(a, b)| (*a - b).abs() <= ROUND * b)
        .then_some(phase)
}
