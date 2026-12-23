use super::{VoxelMaterialError, check_limit, coordinate};
use crate::{Axis, GridGeometry, solid_mask::SolidView};

#[derive(Clone, Copy)]
pub(super) struct FluxTreeCell {
    pub index: u32,
    pub axis: Axis,
    pub parent_high: bool,
}

/// Each fluid cell drains to a parent discovered earlier in the traversal.
/// Use open pressure as the sink if present, or close at the root residual.
pub(super) struct FluxTree {
    pub cells: Vec<FluxTreeCell>,
    pub root: [usize; 3],
    pub depth: usize,
}

impl FluxTree {
    pub fn minimum_payload(fluid_count: usize) -> usize {
        fluid_count * size_of::<FluxTreeCell>()
    }

    pub fn new(
        grid: &GridGeometry,
        solid: SolidView<'_>,
        fluid_count: usize,
        sink: Option<(Axis, usize)>,
        limit: usize,
    ) -> Result<Self, VoxelMaterialError> {
        let counts = grid.counts();
        check_limit(Self::minimum_payload(fluid_count) + grid.cell_len(), limit)?;
        let mut cells = Vec::new();
        cells
            .try_reserve_exact(fluid_count)
            .map_err(|_| VoxelMaterialError::AllocationFailed)?;
        let mut visited = Vec::new();
        visited
            .try_reserve_exact(grid.cell_len())
            .map_err(|_| VoxelMaterialError::AllocationFailed)?;
        visited.resize(grid.cell_len(), false);
        check_limit(
            cells.capacity() * size_of::<FluxTreeCell>() + visited.capacity(),
            limit,
        )?;
        let mut root = [0; 3];
        if let Some((axis, 1)) = sink {
            root[axis.index()] = counts[axis.index()] - 1;
        }
        let index = grid.cell_unchecked(root);
        visited[index] = true;
        // The root has no parent. Its entry is skipped during correction.
        cells.push(FluxTreeCell {
            index: index as u32,
            axis: Axis::X,
            parent_high: false,
        });
        let mut depth = 0;
        // A shortest path through a sliver can concentrate the rounding
        // residual of a whole column into a tiny volume. Grow the full-cell
        // component first, then attach the remaining cells from that tree.
        // The second pass starts with every existing node as a source, so
        // summing the two depths bounds every path to the root.
        let full_first = matches!(solid, SolidView::Cut(_));
        for full_only in [true, false] {
            if (full_only && !full_first) || cells.len() == fluid_count {
                continue;
            }
            let mut first = 0;
            while first < cells.len() {
                let level_end = cells.len();
                for i in first..level_end {
                    append_children(grid, solid, &mut visited, &mut cells, i, full_only);
                }
                if cells.len() > level_end {
                    depth += 1;
                }
                first = level_end;
            }
        }
        if cells.len() != fluid_count {
            return Err(VoxelMaterialError::DisconnectedFluid);
        }
        Ok(Self { cells, root, depth })
    }

    pub fn allocated_bytes(&self) -> usize {
        self.cells.capacity() * size_of::<FluxTreeCell>()
    }
}

fn append_children(
    grid: &GridGeometry,
    solid: SolidView<'_>,
    visited: &mut [bool],
    cells: &mut Vec<FluxTreeCell>,
    parent: usize,
    full_only: bool,
) {
    let cell = coordinate(grid, cells[parent].index as usize);
    let counts = grid.counts();
    for axis in Axis::ALL {
        let d = axis.index();
        for high in [false, true] {
            if (high && cell[d] + 1 == counts[d]) || (!high && cell[d] == 0) {
                continue;
            }
            let mut neighbor = cell;
            neighbor[d] = if high { cell[d] + 1 } else { cell[d] - 1 };
            let index = grid.cell_unchecked(neighbor);
            if full_only
                && let SolidView::Cut(cut) = solid
                && cut.fluid_volumes()[index] != grid.cell_volume()
            {
                continue;
            }
            // A cut can close an entire face even if both cells retain fluid.
            let face = if high { neighbor } else { cell };
            if !visited[index] && !solid.blocks_face(axis, face) {
                visited[index] = true;
                cells.push(FluxTreeCell {
                    index: index as u32,
                    axis,
                    parent_high: !high,
                });
            }
        }
    }
}
