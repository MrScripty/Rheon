use super::{OpenBoundaries, VoxelMaterialError, check_limit, coordinate};
use crate::{Axis, CutCellGeometry, GridGeometry, solid_mask::SolidView};

#[derive(Clone, Copy)]
struct Connections<'a> {
    solid: SolidView<'a>,
    next: Option<&'a CutCellGeometry>,
}

impl Connections<'_> {
    fn full(self, grid: &GridGeometry, i: usize) -> bool {
        let full = |cut: &CutCellGeometry| cut.fluid_volumes()[i] == grid.cell_volume();
        !matches!(self.solid, SolidView::Cut(cut) if !full(cut)) && self.next.is_none_or(full)
    }

    /// Holds fluid at either end of the interval.
    fn wet(self, i: usize) -> bool {
        self.next.is_some_and(|cut| cut.fluid_volumes()[i] > 0.)
            || match self.solid {
                SolidView::Cut(cut) => cut.fluid_volumes()[i] > 0.,
                _ => true,
            }
    }

    fn blocked(self, axis: Axis, p: [usize; 3]) -> bool {
        self.solid.blocks_face(axis, p)
            && self.next.is_none_or(|cut| {
                cut.open_areas(axis)[cut.geometry().face_unchecked(axis, p)] == 0.
            })
    }
}

#[derive(Clone, Copy)]
pub(super) struct FluxTreeCell {
    pub index: u32,
    pub axis: Axis,
    pub parent_high: bool,
    /// Drains through an opening beside it instead of to a parent.
    pub root: bool,
}

/// Each fluid cell drains to a parent discovered earlier in the traversal.
/// Use open pressure as the sink if present, or close at the root residual.
/// Every separate region of fluid needs an opening and a root of its own.
pub(super) struct FluxTree {
    pub cells: Vec<FluxTreeCell>,
    pub root: [usize; 3],
    /// With a pressure opening each extruded cross section can drain
    /// independently. Only the small corrective flux follows this tree.
    pub outlet_span: Option<usize>,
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
        open: OpenBoundaries,
        limit: usize,
    ) -> Result<Self, VoxelMaterialError> {
        Self::build(
            grid,
            Connections { solid, next: None },
            &[],
            fluid_count,
            open,
            limit,
        )
    }

    /// Include every cell holding fluid at either end of a moving
    /// interval. A face can open or close before the next projection.
    pub fn swept(
        old: &CutCellGeometry,
        next: &CutCellGeometry,
        separated: &[usize],
        open: OpenBoundaries,
        limit: usize,
    ) -> Result<Self, VoxelMaterialError> {
        let count = old
            .fluid_volumes()
            .iter()
            .zip(next.fluid_volumes())
            .enumerate()
            .filter(|&(i, (a, b))| (*a > 0. || *b > 0.) && separated.binary_search(&i).is_err())
            .count();
        Self::build(
            old.geometry(),
            Connections {
                solid: SolidView::Cut(old),
                next: Some(next),
            },
            separated,
            count,
            open,
            limit,
        )
    }

    fn build(
        grid: &GridGeometry,
        connections: Connections<'_>,
        separated: &[usize],
        fluid_count: usize,
        open: OpenBoundaries,
        limit: usize,
    ) -> Result<Self, VoxelMaterialError> {
        let solid = connections.solid;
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
        // Fragment rows drain separately to a genuine fluid neighbor.
        // Keep the bulk tree off those cells and their subfaces.
        for &i in separated {
            visited[i] = true;
        }
        check_limit(
            cells.capacity() * size_of::<FluxTreeCell>() + visited.capacity(),
            limit,
        )?;
        let sink = open.pressure_anchor();
        let outlet_span = match (solid, sink) {
            (SolidView::Cut(cut), Some(_)) => cut.spanning_axis().map(Axis::index),
            (SolidView::Step(_), Some(_)) => Some(Axis::Z.index()),
            _ => None,
        };
        let mut root = [0; 3];
        if let Some((axis, 1)) = sink {
            root[axis.index()] = counts[axis.index()] - 1;
        }
        let mut depth = 0;
        // A shortest path through a sliver can concentrate the rounding
        // residual of a whole column into a tiny volume. Grow the full-cell
        // component first, then attach the remaining cells from that tree.
        // The second pass starts with every existing node as a source, so
        // summing the two depths bounds every path to the root.
        let full_first = matches!(solid, SolidView::Cut(_));
        let mut grow = |cells: &mut Vec<FluxTreeCell>, visited: &mut [bool], start: usize| {
            let mut levels = 0;
            for full_only in [true, false] {
                if (full_only && !full_first) || cells.len() == fluid_count {
                    continue;
                }
                let mut first = start;
                while first < cells.len() {
                    let level_end = cells.len();
                    for i in first..level_end {
                        append_children(
                            grid,
                            connections,
                            visited,
                            cells,
                            i,
                            full_only,
                            outlet_span,
                        );
                    }
                    if cells.len() > level_end {
                        levels += 1;
                    }
                    first = level_end;
                }
            }
            depth = depth.max(levels);
        };
        let node = |point, (axis, side): (Axis, usize)| FluxTreeCell {
            index: grid.cell_unchecked(point) as u32,
            axis,
            parent_high: side == 1,
            root: true,
        };
        let at = sink.unwrap_or((Axis::X, 0));
        if let Some(s) = outlet_span {
            // A pressure outlet can absorb the residual of each plane
            // separately.
            for k in 0..counts[s] {
                let mut point = root;
                point[s] = k;
                visited[grid.cell_unchecked(point)] = true;
                cells.push(node(point, at));
            }
            grow(&mut cells, &mut visited, 0);
        } else {
            // A solid that passes through a wall can cover the corner.
            let wet = |i: usize| connections.wet(i);
            let corner = grid.cell_unchecked(root);
            let mut start = Some((corner, at)).filter(|_| wet(corner) && !visited[corner]);
            if start.is_none() && sink.is_none() {
                start = (0..grid.cell_len())
                    .find(|&i| wet(i) && !visited[i])
                    .map(|i| (i, at));
            }
            let mut any = false;
            loop {
                let Some((cell, at)) =
                    start.or_else(|| outlets(grid, open).find(|&(i, _)| wet(i) && !visited[i]))
                else {
                    break;
                };
                let point = coordinate(grid, cell);
                if !any {
                    root = point;
                    any = true;
                }
                start = None;
                visited[cell] = true;
                cells.push(node(point, at));
                let last = cells.len() - 1;
                grow(&mut cells, &mut visited, last);
                if cells.len() == fluid_count {
                    break;
                }
            }
        }
        if cells.len() != fluid_count {
            return Err(VoxelMaterialError::DisconnectedFluid);
        }
        Ok(Self {
            cells,
            root,
            outlet_span,
            depth,
        })
    }

    pub fn allocated_bytes(&self) -> usize {
        self.cells.capacity() * size_of::<FluxTreeCell>()
    }
}

/// Cells next to an opening with a given pressure.
fn outlets(
    grid: &GridGeometry,
    open: OpenBoundaries,
) -> impl Iterator<Item = (usize, (Axis, usize))> + '_ {
    let counts = grid.counts();
    Axis::ALL
        .into_iter()
        .flat_map(|axis| [(axis, 0), (axis, 1)])
        .filter(move |&(axis, side)| {
            open.0[axis.index()][side].is_some_and(|f| f.pressure().is_some())
        })
        .flat_map(move |(axis, side)| {
            let d = axis.index();
            let k = side * (counts[d] - 1);
            (0..grid.cell_len())
                .filter(move |&i| coordinate(grid, i)[d] == k)
                .map(move |i| (i, (axis, side)))
        })
}

fn append_children(
    grid: &GridGeometry,
    connections: Connections<'_>,
    visited: &mut [bool],
    cells: &mut Vec<FluxTreeCell>,
    parent: usize,
    full_only: bool,
    outlet_span: Option<usize>,
) {
    let cell = coordinate(grid, cells[parent].index as usize);
    let counts = grid.counts();
    for axis in Axis::ALL {
        let d = axis.index();
        if outlet_span == Some(d) {
            continue;
        }
        for high in [false, true] {
            if (high && cell[d] + 1 == counts[d]) || (!high && cell[d] == 0) {
                continue;
            }
            let mut neighbor = cell;
            neighbor[d] = if high { cell[d] + 1 } else { cell[d] - 1 };
            let index = grid.cell_unchecked(neighbor);
            if full_only && !connections.full(grid, index) {
                continue;
            }
            // A cut can close an entire face even if both cells retain fluid.
            let face = if high { neighbor } else { cell };
            if !visited[index] && !connections.blocked(axis, face) {
                visited[index] = true;
                cells.push(FluxTreeCell {
                    index: index as u32,
                    axis,
                    parent_high: !high,
                    root: false,
                });
            }
        }
    }
}
