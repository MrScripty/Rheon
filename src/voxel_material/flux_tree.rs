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

    /// The ways out of a voxel, one bit for the low and one for the high face
    /// of each axis, and whether it is full.
    fn ways(self, grid: &GridGeometry, p: [usize; 3], outlet_span: Option<usize>) -> u8 {
        let mut bits = 0;
        for (d, axis) in Axis::ALL.into_iter().enumerate() {
            if outlet_span == Some(d) {
                continue;
            }
            // A cut can close an entire face even if both cells retain fluid.
            let mut above = p;
            above[d] += 1;
            let low = p[d] > 0 && !self.blocked(axis, p);
            let high = above[d] < grid.counts()[d] && !self.blocked(axis, above);
            bits |= (u8::from(low) | u8::from(high) << 1) << (2 * d);
        }
        if self.full(grid, grid.cell_unchecked(p)) {
            bits |= FULL;
        }
        bits
    }
}

/// Marks of a voxel beside the six [Connections::ways] out of it.
const FULL: u8 = 1 << 6;
const VISITED: u8 = 1 << 7;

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
        visited.resize(grid.cell_len(), 0);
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
        let marked: Result<(), std::convert::Infallible> = crate::parallel::try_for_each_chunk_mut(
            &mut visited,
            crate::observation::CalculationStage::FieldUpdate,
            2048,
            |start, marks| {
                crate::parallel::for_each_row_mut(marks, start, counts, |_, [x, y, z], marks| {
                    for (i, mark) in marks.iter_mut().enumerate() {
                        *mark = connections.ways(grid, [x + i, y, z], outlet_span);
                    }
                    Ok(())
                })
            },
        );
        match marked {
            Ok(()) => (),
            Err(never) => match never {},
        }
        // Fragment rows drain separately to a genuine fluid neighbor.
        // Keep the bulk tree off those cells and their subfaces.
        for &i in separated {
            visited[i] |= VISITED;
        }
        let mut root = [0; 3];
        if let Some((axis, 1)) = sink {
            root[axis.index()] = counts[axis.index()] - 1;
        }
        let strides = [1, counts[0], counts[0] * counts[1]];
        let mut depth = 0;
        // A shortest path through a sliver can concentrate the rounding
        // residual of a whole column into a tiny volume. Grow the full-cell
        // component first, then attach the remaining cells from that tree.
        // The second pass starts with every existing node as a source, so
        // summing the two depths bounds every path to the root.
        let full_first = matches!(solid, SolidView::Cut(_));
        let mut grow = |cells: &mut Vec<FluxTreeCell>, visited: &mut [u8], start: usize| {
            let mut levels = 0;
            for full_only in [true, false] {
                if (full_only && !full_first) || cells.len() == fluid_count {
                    continue;
                }
                let mut first = start;
                while first < cells.len() {
                    let level_end = cells.len();
                    for i in first..level_end {
                        append_children(strides, visited, cells, i, full_only);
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
                visited[grid.cell_unchecked(point)] |= VISITED;
                cells.push(node(point, at));
            }
            grow(&mut cells, &mut visited, 0);
        } else {
            // A solid that passes through a wall can cover the corner.
            let wet = |i: usize| connections.wet(i);
            let corner = grid.cell_unchecked(root);
            let mut start = if wet(corner) && visited[corner] & VISITED == 0 {
                Some((corner, at))
            } else if sink.is_none() {
                let mut all = 0..grid.cell_len();
                all.find(|&i| wet(i) && visited[i] & VISITED == 0)
                    .map(|i| (i, at))
            } else {
                None
            };
            while cells.len() < fluid_count {
                // A closed tank has one region.
                let next = start.take().or_else(|| {
                    outlets(grid, open).find(|&(i, _)| wet(i) && visited[i] & VISITED == 0)
                });
                let Some((cell, at)) = next else {
                    break;
                };
                let point = coordinate(grid, cell);
                if cells.is_empty() {
                    root = point;
                }
                visited[cell] |= VISITED;
                let first = cells.len();
                cells.push(node(point, at));
                grow(&mut cells, &mut visited, first);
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
    strides: [usize; 3],
    visited: &mut [u8],
    cells: &mut Vec<FluxTreeCell>,
    parent: usize,
    full_only: bool,
) {
    let cell = cells[parent].index as usize;
    let ways = visited[cell];
    for (d, axis) in Axis::ALL.into_iter().enumerate() {
        for high in [false, true] {
            if ways >> (2 * d + usize::from(high)) & 1 == 0 {
                continue;
            }
            let index = if high {
                cell + strides[d]
            } else {
                cell - strides[d]
            };
            let mark = &mut visited[index];
            if *mark & VISITED == 0 && (!full_only || *mark & FULL != 0) {
                *mark |= VISITED;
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
