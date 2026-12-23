//! Orientation of unresolved wall films under locally extensional flow.
//!
//! A corner wedge can be surrounded entirely by the other phase. The
//! adjacent fractions then give the same plane every step, even when
//! the velocity is stretching the wedge toward an exit. In that case
//! carry the orientation with the diagonal part of the local deformation.
//! Always fit its offset anew from the conserved fraction.
mod count;

use super::{Error, State, coordinate};
use crate::{
    Axis, GridGeometry,
    periodic::PeriodicAxes,
    solid_mask::SolidView,
    voxel_material::{OpenBoundaries, boundary::face_side, check_limit},
};
use std::mem::size_of;

type Normal = [f64; 3];

#[derive(Default)]
pub(crate) struct WallPlanes {
    entries: Vec<Entry>,
    accepted: usize,
}

#[derive(Default)]
struct Entry {
    cell: usize,
    planes: [Normal; 2],
}

fn wall_cells<'a>(
    grid: &'a GridGeometry,
    periodic: PeriodicAxes,
    open: OpenBoundaries,
    solid: Option<SolidView<'a>>,
) -> impl Iterator<Item = usize> + 'a {
    (0..grid.cell_len()).filter(move |&cell| {
        let p = coordinate(grid, cell);
        !solid.is_some_and(|s| s.contains_cell(p))
            && Axis::ALL.into_iter().any(|a| {
                let d = a.index();
                [0, 1].into_iter().any(|side| {
                    let mut face = p;
                    let count = grid.counts()[d];
                    face[d] = periodic.canonical_face(d, p[d] + side, count);
                    let interior = periodic.active_face(d, face[d], count)
                        && !solid.is_some_and(|s| s.blocks_face(a, face));
                    !interior
                        && face_side(face[d], count)
                            .and_then(|side| open.0[d][side])
                            .is_none()
                })
            })
    })
}

impl WallPlanes {
    pub(crate) fn payload(state: &State) -> Result<usize, Error> {
        Self::geometry_payload(state.geometry(), state.periodic, state.open, state.solid())
    }

    pub(crate) fn geometry_payload(
        grid: &GridGeometry,
        periodic: PeriodicAxes,
        open: OpenBoundaries,
        solid: Option<SolidView<'_>>,
    ) -> Result<usize, Error> {
        count::wall_cell_count(grid, periodic, open, solid)
            .checked_mul(size_of::<Entry>())
            .ok_or(Error::CapacityOverflow)
    }

    pub(crate) fn new(state: &State, used: usize, limit: usize) -> Result<Self, Error> {
        let check = |bytes| {
            check_limit(
                used.checked_add(bytes).ok_or(Error::CapacityOverflow)?,
                limit,
            )
        };
        let bytes = Self::payload(state)?;
        check(bytes)?;
        let expected = bytes / size_of::<Entry>();
        let mut entries = Vec::new();
        entries
            .try_reserve_exact(expected)
            .map_err(|_| Error::AllocationFailed)?;
        let mut history = Self {
            entries,
            accepted: 0,
        };
        check(history.allocated_bytes())?;
        for cell in wall_cells(state.geometry(), state.periodic, state.open, state.solid()) {
            // Never grow past the preflight allocation, even if a new
            // wall rule is added without updating the rectangular count.
            if history.entries.len() == expected {
                return Err(Error::ArithmeticFailure);
            }
            history.entries.push(Entry {
                cell,
                ..Default::default()
            });
        }
        if history.entries.len() != expected {
            return Err(Error::ArithmeticFailure);
        }
        Ok(history)
    }

    pub(crate) fn allocated_bytes(&self) -> usize {
        self.entries.capacity() * size_of::<Entry>()
    }

    pub(crate) fn commit(&mut self) {
        self.accepted ^= 1;
    }

    /// The accepted normal of a cell beside a wall.
    pub(super) fn accepted(&self, cell: usize) -> Option<Normal> {
        let i = self.entries.binary_search_by_key(&cell, |e| e.cell).ok()?;
        Some(self.entries[i].planes[self.accepted])
    }

    /// Replace the candidate of a cell beside a wall. Visit every fluid
    /// cell, including pure ones, so that nothing remains of an earlier
    /// attempt when the candidates are published.
    pub(super) fn set_candidate(&mut self, cell: usize, normal: Normal) {
        if let Ok(i) = self.entries.binary_search_by_key(&cell, |e| e.cell) {
            self.entries[i].planes[self.accepted ^ 1] = normal;
        }
    }
}

pub(super) struct Orientation<'a> {
    pub(super) old: Normal,
    /// Stays zero unless the wall film determines the plane.
    pub(super) next: &'a mut Normal,
}

impl Orientation<'_> {
    pub(super) fn deform(self, sampled: Normal, strain: Normal) -> Normal {
        let dot = (0..3).map(|d| self.old[d] * sampled[d]).sum::<f64>();
        let n = if dot > 0. { self.old } else { sampled };
        // For locally affine, axis-aligned strain a material plane's
        // normal transforms by the inverse transpose of the flow map.
        let projected = std::array::from_fn::<_, 3, _>(|d| n[d] * (-strain[d]).exp());
        let scale = projected.into_iter().map(f64::abs).fold(0., f64::max);
        if scale > 0. {
            *self.next = projected.map(|a| a / scale);
        }
        n
    }
}
