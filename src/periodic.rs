//! Topology of opposite Cartesian faces for the binary64 MAC solver.

use crate::{Axis, GridGeometry};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct PeriodicAxes(pub [bool; 3]);

impl PeriodicAxes {
    pub fn previous(self, d: usize, index: usize, count: usize) -> usize {
        if self.0[d] && index == 0 {
            count - 1
        } else {
            index - 1
        }
    }

    pub fn next(self, d: usize, index: usize, count: usize) -> usize {
        if self.0[d] && index + 1 == count {
            0
        } else {
            index + 1
        }
    }

    pub fn active_face(self, d: usize, index: usize, count: usize) -> bool {
        index < count && (index > 0 || self.0[d])
    }

    pub fn canonical_face(self, d: usize, index: usize, count: usize) -> usize {
        if self.0[d] && index == count {
            0
        } else {
            index
        }
    }

    pub fn copy_seam(self, grid: &GridGeometry, axis: Axis, field: &mut [f64]) {
        let d = axis.index();
        if self.0[d] {
            for lower in lower_plane(grid, d) {
                let mut upper = lower;
                upper[d] = grid.counts()[d];
                field[grid.face_unchecked(axis, upper)] = field[grid.face_unchecked(axis, lower)];
            }
        }
    }
}

pub(crate) fn lower_plane(grid: &GridGeometry, d: usize) -> impl Iterator<Item = [usize; 3]> {
    let mut dims = grid.counts();
    dims[d] = 1;
    let [nx, ny, nz] = dims;
    (0..nz).flat_map(move |z| (0..ny).flat_map(move |y| (0..nx).map(move |x| [x, y, z])))
}
