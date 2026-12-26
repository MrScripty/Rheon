//! Symmetric W-cycle for the integrated, variable-density voxel operator.
//! P assigns one pressure per 2x2x2 aggregate of fluid cells. Layers that are
//! already wide for a level stay single, see [pair_layers]. Pᵀ sums
//! integrated residuals. In PᵀAP internal edges cancel and every crossing
//! edge retains its original conductance, including periodic seam edges.
//! Full cells inside a solid have no transfer and no incident edges.
//!
//! The finest level uses damped Jacobi sweeps, since cut cells can add links
//! between any two cells. Coarser levels relax the cells of a checkerboard,
//! one color after the other, and in reverse order on the way back.
use super::{PressureError, PressureOperator, allocate, block_sum};

const DAMPING: f64 = 0.9;
const COARSE_SWEEPS: usize = 16;
// Piecewise constant prolongation concentrates the gradient on one face
// in two. A positive correction scale preserves symmetry and definiteness.
const CORRECTION: f64 = 1.7;
// Visits of each coarser level. With one visit, the error of the piecewise
// constant transfers grows with the number of levels. A second visit adds
// little work, because a level has an eighth of the cells of the one above.
//
// Two equal visits keep the cycle symmetric. It also stays positive definite
// if every level below the first is visited twice. Let the preconditioned
// spectrum of a level reach at most 1, which holds for the coarsest one. The
// scaled correction raises it to at most CORRECTION on the next level. The
// second visit maps each value v to 1 - (1 - v)^2, which lies in (0, 1] for
// v < 2. With single visits in between, the factors multiply beyond 2.
const VISITS: usize = 2;

#[derive(Clone, Copy, Default)]
struct Row {
    lower: [f64; 3],
    boundary: f64,
    /// Inverse of the diagonal, or zero without any edge.
    inverse: f64,
}

struct Level {
    counts: [usize; 3],
    layers: [Layers; 3],
    rows: Vec<Row>,
    rhs: Vec<f64>,
    x: Vec<f64>,
    work: Vec<f64>,
}

pub(super) struct Multigrid {
    pub(super) reference: usize,
    levels: Vec<Level>,
}

/// How the layers of a level along one axis hold those of the finer one.
#[derive(Clone)]
struct Layers {
    /// First finer layer of each layer, and the end.
    first: Box<[u32]>,
    /// Layer that holds each finer one.
    parent: Box<[u32]>,
}

impl Layers {
    fn new(first: Vec<u32>) -> Self {
        let parent = (0..)
            .zip(first.windows(2))
            .flat_map(|(i, w)| std::iter::repeat_n(i, (w[1] - w[0]) as usize))
            .collect();
        Self {
            first: first.into(),
            parent,
        }
    }

    fn len(&self) -> usize {
        self.first.len() - 1
    }

    fn children(&self, i: usize) -> std::ops::Range<usize> {
        self.first[i] as usize..self.first[i + 1] as usize
    }

    /// Whether a finer layer is the first one in its layer.
    fn leads(&self, child: usize) -> bool {
        self.first[self.parent[child] as usize] as usize == child
    }
}

/// Levels that may leave layers single. Later ones merge every pair, which
/// bounds the number of levels.
const GRADED_LEVELS: usize = 12;

/// First finer layer of each coarse one, and the end, for each axis and
/// level. `widths` holds the layers of the finest level in units of the
/// smallest.
///
/// A level merges neighbors that are still narrow for it. So all of its cells
/// get about the same width along each axis. Otherwise flat cells would keep
/// the pressure smooth across their flat side only, where the coarser
/// levels cannot resolve the rest. Equal layers merge in pairs.
pub(crate) fn pair_layers(mut widths: [Vec<f64>; 3]) -> Vec<[Vec<u32>; 3]> {
    let mut levels = Vec::new();
    let mut target = 1.;
    while widths.iter().any(|w| w.len() > 2) {
        target *= 2.;
        let graded = levels.len() < GRADED_LEVELS;
        let next = widths.each_ref().map(|widths| {
            let mut first = vec![0];
            let mut merged = Vec::new();
            let mut i = 0;
            while i < widths.len() {
                let pair = widths.get(i + 1).map(|w| widths[i] + w);
                let pair = pair.filter(|w| !graded || *w <= 1.5 * target);
                merged.push(pair.unwrap_or(widths[i]));
                i += 1 + usize::from(pair.is_some());
                first.push(i as u32);
            }
            (first, merged)
        });
        if (0..3).all(|d| next[d].1.len() == widths[d].len()) {
            // All layers are still wide for this level.
            continue;
        }
        let [x, y, z] = next;
        widths = [x.1, y.1, z.1];
        levels.push([x.0, y.0, z.0]);
    }
    levels
}

fn shapes(counts: [usize; 3]) -> impl Iterator<Item = [usize; 3]> {
    std::iter::successors(Some(counts), |n| {
        n.iter().any(|&x| x > 2).then(|| n.map(|x| x.div_ceil(2)))
    })
    .skip(1)
}

fn index([nx, ny, _]: [usize; 3], [i, j, k]: [usize; 3]) -> usize {
    i + nx * (j + ny * k)
}

fn visit_cells(counts: [usize; 3], mut visit: impl FnMut([usize; 3], usize)) {
    let [nx, ny, nz] = counts;
    for k in 0..nz {
        for j in 0..ny {
            for i in 0..nx {
                let p = [i, j, k];
                visit(p, index(counts, p));
            }
        }
    }
}

/// Set each cell from its position and index, in parallel on large levels.
fn update_cells(
    counts: [usize; 3],
    values: &mut [f64],
    update: impl Fn([usize; 3], usize, &mut f64) + Sync,
) {
    update_rows(counts, values, |first, p, row| {
        for (i, value) in row.iter_mut().enumerate() {
            update([p[0] + i, p[1], p[2]], first + i, value);
        }
    });
}

/// As [update_cells] for a row or a part of it, from its first cell on.
fn update_rows(
    counts: [usize; 3],
    values: &mut [f64],
    update: impl Fn(usize, [usize; 3], &mut [f64]) + Sync,
) {
    let result: Result<(), std::convert::Infallible> = crate::parallel::try_for_each_chunk_mut(
        values,
        crate::observation::CalculationStage::Jacobi,
        2048,
        |start, values| {
            crate::parallel::for_each_row_mut(values, start, counts, |first, p, row| {
                update(first, p, row);
                Ok(())
            })
        },
    );
    match result {
        Ok(()) => (),
        Err(never) => match never {},
    }
}

fn parent(layers: &[Layers; 3], p: [usize; 3]) -> usize {
    let counts = [0, 1, 2].map(|d| layers[d].len());
    index(counts, [0, 1, 2].map(|d| layers[d].parent[p[d]] as usize))
}

impl Multigrid {
    pub(super) fn minimum_bytes(counts: [usize; 3]) -> Option<usize> {
        let mut finer = counts;
        shapes(counts).try_fold(0usize, |total, n| {
            // The first finer layer of each layer, the end and all parents.
            let layers = n.iter().chain(&finer).sum::<usize>() + 3;
            finer = n;
            let cells = n.into_iter().try_fold(1usize, usize::checked_mul)?;
            let data = cells.checked_mul(size_of::<Row>() + 3 * size_of::<f64>())?;
            total
                .checked_add(size_of::<Level>() + layers * size_of::<u32>())?
                .checked_add(data)
        })
    }

    pub(super) fn new(counts: [usize; 3]) -> Result<Self, PressureError> {
        Self::with_layers(counts.map(|n| vec![1.; n]))
    }

    /// For layers of different widths, see [pair_layers].
    pub(super) fn with_layers(widths: [Vec<f64>; 3]) -> Result<Self, PressureError> {
        let pairs = pair_layers(widths);
        let mut levels = Vec::new();
        levels
            .try_reserve_exact(pairs.len())
            .map_err(|_| PressureError::AllocationFailed)?;
        for first in pairs {
            let layers = first.map(Layers::new);
            let counts = layers.each_ref().map(Layers::len);
            let cells = counts.iter().product();
            let mut rows = Vec::new();
            rows.try_reserve_exact(cells)
                .map_err(|_| PressureError::AllocationFailed)?;
            rows.resize(cells, Row::default());
            levels.push(Level {
                counts,
                layers,
                rows,
                rhs: allocate(cells)?,
                x: allocate(cells)?,
                work: allocate(cells)?,
            });
        }
        Ok(Self {
            levels,
            reference: 0,
        })
    }

    pub(super) fn allocated_bytes(&self) -> Result<usize, PressureError> {
        let mut total = self.levels.capacity() * size_of::<Level>();
        for level in &self.levels {
            for bytes in [
                level.rows.capacity() * size_of::<Row>(),
                level.rhs.capacity() * size_of::<f64>(),
                level.x.capacity() * size_of::<f64>(),
                level.work.capacity() * size_of::<f64>(),
                level
                    .layers
                    .iter()
                    .map(|l| (l.first.len() + l.parent.len()) * size_of::<u32>())
                    .sum(),
            ] {
                total = total
                    .checked_add(bytes)
                    .ok_or(PressureError::AllocationFailed)?;
            }
        }
        Ok(total)
    }

    /// Reuse allocations, but rebuild coefficients on every changed RHS.
    /// The same workspace can see different fractions and boundary types.
    pub(super) fn prepare(&mut self, op: &PressureOperator<'_>) -> Result<(), PressureError> {
        let counts = op.geometry().counts();
        let (first, rest) = self
            .levels
            .split_first_mut()
            .ok_or(PressureError::InvalidSettings)?;
        first.rows.fill(Row::default());
        op.visit_box_edges(|p, lower| first.add_child(p, lower, 0.0))?;
        let [nx, ny, _] = counts;
        op.pressure_faces(|i, weight, _| {
            let p = [i % nx, i / nx % ny, i / (nx * ny)];
            first.rows[parent(&first.layers, p)].boundary += weight;
            Ok(())
        })?;
        first.finish()?;
        let mut previous = first;
        for next in rest {
            next.rows.fill(Row::default());
            visit_cells(previous.counts, |p, i| {
                let cell = previous.rows[i];
                next.add_child(p, cell.lower, cell.boundary);
            });
            next.finish()?;
            previous = next;
        }
        Ok(())
    }

    pub(super) fn apply(
        &mut self,
        op: &PressureOperator<'_>,
        rhs: &mut [f64],
        x: &mut [f64],
        work: &mut [f64],
    ) -> Result<(), PressureError> {
        // Lift a gauge-eliminated residual back to the full compatible
        // system. The adjoint map subtracts x[reference] on return. Only scratch
        // changes here. The original physical RHS is always tested intact.
        let gauge = op.has_gauge();
        if gauge {
            rhs[self.reference] = 0.0;
            let values = &*rhs;
            rhs[self.reference] = -block_sum(values.len(), |i| values[i]);
        }
        let counts = op.geometry().counts();
        let diagonal = op.prepared_diagonal()?;
        let (residual, n) = (&*rhs, x.len());
        if residual.len() != n || work.len() != n || diagonal.len() != n {
            return Err(crate::OperatorError::LengthMismatch.into());
        }
        update_cells(counts, x, |_, i, v| {
            *v = DAMPING * residual[i] / diagonal[i]
        });
        op.apply_full(x, work)?;
        correct(counts, rhs, work, x, &mut self.levels);
        op.clear_solid_pressure(x);
        op.apply_full(x, work)?;
        let (residual, product) = (&*rhs, &*work);
        update_cells(counts, x, |_, i, v| {
            *v += DAMPING * (residual[i] - product[i]) / diagonal[i];
        });
        if gauge {
            rhs[self.reference] = 0.0;
            let shift = x[self.reference];
            update_cells(counts, x, |_, _, v| *v -= shift);
            op.clear_solid_pressure(x);
        }
        Ok(())
    }
}

impl Level {
    fn add_child(&mut self, p: [usize; 3], lower: [f64; 3], boundary: f64) {
        let row = &mut self.rows[parent(&self.layers, p)];
        row.boundary += boundary;
        for d in 0..3 {
            // Skip edges inside one aggregate, including a collapsed seam.
            if self.counts[d] > 1 && self.layers[d].leads(p[d]) {
                row.lower[d] += lower[d];
            }
        }
    }

    fn edges(counts: [usize; 3], rows: &[Row], mut visit: impl FnMut(usize, usize, f64)) {
        let [nx, ny, _] = counts;
        let stride = [1, nx, nx * ny];
        visit_cells(counts, |p, i| {
            for d in 0..3 {
                let j = if p[d] == 0 {
                    i + (counts[d] - 1) * stride[d]
                } else {
                    i - stride[d]
                };
                visit(i, j, rows[i].lower[d]);
            }
        });
    }

    fn finish(&mut self) -> Result<(), PressureError> {
        // Use the RHS as temporary storage for the diagonal.
        for (v, row) in self.rhs.iter_mut().zip(&self.rows) {
            *v = row.boundary;
        }
        let diagonal = &mut self.rhs;
        Self::edges(self.counts, &self.rows, |i, j, w| {
            diagonal[i] += w;
            diagonal[j] += w;
        });
        for (row, &d) in self.rows.iter_mut().zip(&self.rhs) {
            if !d.is_finite() || d < 0.0 {
                return Err(PressureError::Breakdown { iteration: 0 });
            }
            row.inverse = if d > 0.0 { 1.0 / d } else { 0.0 };
        }
        Ok(())
    }

    /// Set `work` from the values of `x`, one row or part of a row at a time.
    fn gather(&mut self, fill: impl Fn(&Self, [usize; 3], usize, &mut [f64]) + Sync) {
        let mut work = std::mem::take(&mut self.work);
        update_rows(self.counts, &mut work, |first, p, row| {
            fill(self, p, first, row);
        });
        self.work = work;
    }

    /// Integrated divergence of the pressure gradient.
    fn multiply(&mut self) {
        self.gather(|level, p, first, out| {
            let row = level.row(p, first);
            for (k, v) in out.iter_mut().enumerate() {
                *v = row.product(p[0] + k);
            }
        });
    }

    /// Add the damped defect, divided by the diagonal, to all cells.
    fn relax(&mut self) {
        self.gather(|level, p, first, out| {
            let row = level.row(p, first);
            for (k, v) in out.iter_mut().enumerate() {
                *v = row.relaxed(p[0] + k, level.rhs[first + k], DAMPING);
            }
        });
        std::mem::swap(&mut self.x, &mut self.work);
    }

    /// Solve each equation of one color for its own pressure. All of them
    /// use old values, so an odd periodic axis may link two of these cells.
    fn relax_color(&mut self, color: usize) {
        self.gather(|level, p, first, out| {
            out.copy_from_slice(&level.x[first..first + out.len()]);
            let row = level.row(p, first);
            let skip = usize::from(self::color(p) != color);
            for (k, v) in out.iter_mut().enumerate().skip(skip).step_by(2) {
                *v = row.relaxed(p[0] + k, level.rhs[first + k], 1.0);
            }
        });
        std::mem::swap(&mut self.x, &mut self.work);
    }

    /// The row through a cell at position `p` with index `i`.
    fn row(&self, p: [usize; 3], i: usize) -> Line<'_> {
        let [nx, ny, nz] = self.counts;
        let [_, j, k] = p;
        let start = |j: usize, k: usize| nx * (j + ny * k);
        debug_assert_eq!(start(j, k) + p[0], i);
        let x = |j, k| &self.x[start(j, k)..][..nx];
        let rows = |j, k| &self.rows[start(j, k)..][..nx];
        let [up_y, up_z] = [(j + 1) % ny, (k + 1) % nz];
        Line {
            last: [j + 1 == ny, k + 1 == nz],
            x: x(j, k),
            below: [x((j + ny - 1) % ny, k), x(j, (k + nz - 1) % nz)],
            above: [x(up_y, k), x(j, up_z)],
            rows: rows(j, k),
            rows_above: [rows(up_y, k), rows(j, up_z)],
        }
    }
}

/// One row along x with its neighbors on both sides in y and z.
struct Line<'a> {
    /// Whether the neighbors above lie across a seam.
    last: [bool; 2],
    x: &'a [f64],
    below: [&'a [f64]; 2],
    above: [&'a [f64]; 2],
    rows: &'a [Row],
    rows_above: [&'a [Row]; 2],
}

impl Line<'_> {
    /// Gather the fluxes in the order in which a serial loop over the cells
    /// would add each edge to both of its ends.
    #[inline(always)]
    fn product(&self, i: usize) -> f64 {
        let n = self.x.len();
        let x = self.x[i];
        let row = &self.rows[i];
        let end = i + 1 == n;
        let next = if end { 0 } else { i + 1 };
        let previous = if i == 0 { n - 1 } else { i - 1 };
        let along = self.rows[next].lower[0] * (self.x[next] - x);
        let [y, z] = [0, 1].map(|d| self.rows_above[d][i].lower[d + 1] * (self.above[d][i] - x));
        let mut value = row.boundary * x;
        if self.last[1] {
            value -= z;
        }
        if self.last[0] {
            value -= y;
        }
        if end {
            value -= along;
        }
        value += row.lower[0] * (x - self.x[previous]);
        value += row.lower[1] * (x - self.below[0][i]);
        value += row.lower[2] * (x - self.below[1][i]);
        if !end {
            value -= along;
        }
        if !self.last[0] {
            value -= y;
        }
        if !self.last[1] {
            value -= z;
        }
        value
    }

    #[inline(always)]
    fn relaxed(&self, i: usize, rhs: f64, damping: f64) -> f64 {
        self.x[i] + damping * self.rows[i].inverse * (rhs - self.product(i))
    }
}

/// Color of a cell on a checkerboard.
fn color(p: [usize; 3]) -> usize {
    (p[0] + p[1] + p[2]) % 2
}

fn correct(counts: [usize; 3], rhs: &[f64], ax: &[f64], x: &mut [f64], levels: &mut [Level]) {
    let (level, rest) = levels
        .split_first_mut()
        .expect("voxel grids have at least four cells per axis");
    let [nx, ny, _] = counts;
    let layers = &level.layers;
    update_rows(level.counts, &mut level.rhs, |_, p, out| {
        // Up to four rows of the finer level, in storage order.
        let [y, z] = [1, 2].map(|d| layers[d].children(p[d]));
        let rows = [[0, 0], [1, 0], [0, 1], [1, 1]].map(|[j, k]| {
            let start = nx * (y.start + j + ny * (z.start + k));
            (j < y.len() && k < z.len()).then(|| (&rhs[start..][..nx], &ax[start..][..nx]))
        });
        for (i, out) in out.iter_mut().enumerate() {
            let children = layers[0].children(p[0] + i);
            let first = children.start;
            let mut value = 0.0;
            for (rhs, ax) in rows.iter().flatten() {
                value += rhs[first] - ax[first];
                if children.len() > 1 {
                    value += rhs[first + 1] - ax[first + 1];
                }
            }
            *out = value;
        }
    });
    // The first sweep starts from zero.
    let coarsest = rest.is_empty();
    let (coarse, rows) = (&level.rhs, &level.rows);
    update_cells(level.counts, &mut level.x, |p, i, v| {
        *v = match (coarsest, color(p)) {
            (true, _) => DAMPING * rows[i].inverse * coarse[i],
            (false, 0) => rows[i].inverse * coarse[i],
            (false, _) => 0.0,
        };
    });
    if coarsest {
        // A fixed count keeps the preconditioner linear even for a singular
        // sealed box. The incoming residual lies in its compatible subspace.
        for _ in 1..COARSE_SWEEPS {
            level.relax();
        }
    } else {
        level.relax_color(1);
        for _ in 0..VISITS {
            level.multiply();
            correct(level.counts, &level.rhs, &level.work, &mut level.x, rest);
        }
        level.relax_color(1);
        level.relax_color(0);
    }
    let ([nx, ny, _], values) = (level.counts, &level.x);
    let layers = &level.layers;
    update_rows(counts, x, |_, [i, j, k], out| {
        let [j, k] = [layers[1].parent[j], layers[2].parent[k]].map(|v| v as usize);
        let row = &values[nx * (j + ny * k)..][..nx];
        for (v, &parent) in out.iter_mut().zip(&layers[0].parent[i..]) {
            *v += CORRECTION * row[parent as usize];
        }
    });
}

#[cfg(test)]
mod tests {
    use super::super::compensated_sum;
    use super::*;
    use crate::{
        Axis, GridGeometry, SolidMask, operator::OpenPressureBoundary, periodic::PeriodicAxes,
        solid_mask::SolidView,
    };

    #[test]
    fn coarse_energy_matches_fine_fluxes_and_the_cycle_is_symmetric() {
        // Exercise an odd periodic seam, a baffle, the collapsed axes in
        // deep levels, and pressure faces when reusing the same buffers.
        let grid = GridGeometry::new([17, 7, 5], [0.13, 0.2, 0.4], [0.0; 3]).unwrap();
        let mask = SolidMask::from_cells(&grid, [[2, 1, 1], [2, 1, 2], [2, 2, 2]]).unwrap();
        let density = Axis::ALL.map(|axis| {
            (0..grid.face_len(axis))
                .map(|i| 1.0 + (i % 13) as f64 * 2.25)
                .collect::<Vec<_>>()
        });
        let mut weights = Axis::ALL.map(|axis| vec![0.0; grid.face_len(axis)]);
        let n = grid.cell_len();
        let mut diagonal = vec![0.0; n];
        let mut mg = Multigrid::new(grid.counts()).unwrap();
        mg.reference = 11;
        for open in [true, false] {
            let op = PressureOperator::with_periodic_face_densities(
                &grid,
                density.each_ref().map(Vec::as_slice),
                PeriodicAxes([!open, true, false]),
            )
            .unwrap()
            .with_solid(Some(SolidView::Mask(&mask)))
            .with_open_faces(open.then_some(OpenPressureBoundary {
                profile: None,
                pressure: [[None, Some(2.0)], [None; 2], [Some(-1.0), None]],
                normal_velocity: [[0.0; 2]; 3],
            }));
            let prepared = op
                .prepare_box(weights.each_mut().map(Vec::as_mut_slice), &mut diagonal)
                .unwrap();
            mg.prepare(&prepared).unwrap();
            for (depth, level) in mg.levels.iter_mut().enumerate() {
                for (i, v) in level.x.iter_mut().enumerate() {
                    *v = (i % 7) as f64 - 4.0;
                }
                level.multiply();
                // Gathering must round exactly as the scattered edge loop.
                let mut scattered = level
                    .rows
                    .iter()
                    .zip(&level.x)
                    .map(|(row, x)| row.boundary * x)
                    .collect::<Vec<_>>();
                Level::edges(level.counts, &level.rows, |i, j, w| {
                    let flux = w * (level.x[i] - level.x[j]);
                    scattered[i] += flux;
                    scattered[j] -= flux;
                });
                assert_eq!(level.work, scattered);
                let mut values = vec![0.0; n];
                let mut expected = vec![0.0; level.rows.len()];
                let mut product = vec![0.0; n];
                let map = |p: [usize; 3]| index(level.counts, p.map(|v| v >> (depth + 1)));
                visit_cells(grid.counts(), |p, i| {
                    if !mask.contains_cell(p) {
                        values[i] = level.x[map(p)];
                    }
                });
                op.apply_full(&values, &mut product).unwrap();
                visit_cells(grid.counts(), |p, i| expected[map(p)] += product[i]);
                for (a, b) in level.work.iter().zip(expected) {
                    assert!((a - b).abs() < 5e-13, "level {depth}: {a} vs {b}");
                }
            }
            let mut cycle = |seed| {
                let mut r = (0..n)
                    .map(|i| ((i * seed) % 23) as f64 - 11.0)
                    .collect::<Vec<_>>();
                prepared.clear_solid_pressure(&mut r);
                if !open {
                    r[mg.reference] = 0.0;
                }
                let mut x = vec![0.0; n];
                mg.apply(&prepared, &mut r, &mut x, &mut vec![0.0; n])
                    .unwrap();
                (r, x)
            };
            let (r, x) = cycle(5usize);
            let (s, y) = cycle(13usize);
            let dot = |a: &[f64], b: &[f64]| compensated_sum(a.iter().zip(b).map(|(a, b)| a * b));
            assert!(dot(&r, &x) > 0.0 && dot(&s, &y) > 0.0);
            assert!((dot(&r, &y) - dot(&s, &x)).abs() < 1e-12 * dot(&r, &x));
        }
    }

    #[cfg(feature = "parallel")]
    #[test]
    fn the_cycle_does_not_depend_on_the_thread_count() {
        // The first coarse level is large enough to run in parallel.
        let grid = GridGeometry::new([64, 64, 40], [0.1; 3], [0.0; 3]).unwrap();
        let n = grid.cell_len();
        let density = Axis::ALL.map(|axis| {
            (0..grid.face_len(axis))
                .map(|i| 1.0 + (i % 13) as f64 * 2.25)
                .collect::<Vec<_>>()
        });
        let op = PressureOperator::with_periodic_face_densities(
            &grid,
            density.each_ref().map(Vec::as_slice),
            PeriodicAxes([true, false, false]),
        )
        .unwrap();
        let cycle = |threads| {
            let run = || {
                let mut weights = Axis::ALL.map(|axis| vec![0.0; grid.face_len(axis)]);
                let mut diagonal = vec![0.0; n];
                let prepared = op
                    .prepare_box(weights.each_mut().map(Vec::as_mut_slice), &mut diagonal)
                    .unwrap();
                let mut mg = Multigrid::new(grid.counts()).unwrap();
                mg.prepare(&prepared).unwrap();
                assert!(mg.levels[0].rows.len() >= 16 * 1024);
                let mut r = (0..n)
                    .map(|i| ((i * 5) % 23) as f64 / 7.0 - 1.5)
                    .collect::<Vec<_>>();
                let mut x = vec![0.0; n];
                mg.apply(&prepared, &mut r, &mut x, &mut vec![0.0; n])
                    .unwrap();
                x.iter().map(|v| v.to_bits()).collect::<Vec<_>>()
            };
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap()
                .install(run)
        };
        assert_eq!(cycle(1), cycle(4));
    }

    #[test]
    fn iterations_barely_grow_with_the_grid() {
        use crate::{PressureSettings, PressureWorkspace};
        let solve = |n: usize| {
            let grid = GridGeometry::new([n as u64; 3], [1. / n as f64; 3], [0.0; 3]).unwrap();
            // Water below air, with the density ratio of a real surface.
            let density = Axis::ALL.map(|axis| {
                let [nx, ny, nz] = grid.face_counts(axis);
                (0..nz)
                    .flat_map(|_| 0..ny)
                    .flat_map(|j| std::iter::repeat_n(if 2 * j < n { 1000. } else { 1.2 }, nx))
                    .collect::<Vec<_>>()
            });
            let op = PressureOperator::with_periodic_face_densities(
                &grid,
                density.each_ref().map(Vec::as_slice),
                PeriodicAxes([false; 3]),
            )
            .unwrap();
            let mut weights = Axis::ALL.map(|axis| vec![0.0; grid.face_len(axis)]);
            let mut diagonal = vec![0.0; grid.cell_len()];
            let prepared = op
                .prepare_box(weights.each_mut().map(Vec::as_mut_slice), &mut diagonal)
                .unwrap();
            // Equal and opposite sources in two corners.
            let mut rhs = vec![0.0; grid.cell_len()];
            rhs[0] = 1.0;
            rhs[grid.cell_len() - 1] = -1.0;
            let mut workspace = PressureWorkspace::with_multigrid(&grid, 1 << 30).unwrap();
            let settings = PressureSettings {
                relative_residual: 1e-9,
                absolute_residual: 0.0,
                divergence_limit: f64::MAX,
                max_iterations: 200,
            };
            workspace
                .solve_rhs(&prepared, &rhs, 1.0, settings, || false)
                .unwrap()
                .iterations
        };
        let [coarse, fine] = [16, 64].map(solve);
        println!("{coarse} and {fine} iterations");
        assert!(fine <= coarse + coarse / 2, "{coarse} to {fine}");
    }

    #[test]
    fn layers_pair_up_once_they_are_narrow_for_their_level() {
        let equal = pair_layers([vec![1.; 9], vec![1.; 4], vec![1.; 2]]);
        let first = [[0, 2, 4, 6, 8, 9].to_vec(), vec![0, 2, 4], vec![0, 2]];
        assert_eq!(equal[0], first);
        assert_eq!(equal.len(), 3);
        let shapes = shapes([9, 4, 2]).collect::<Vec<_>>();
        let counts = equal.iter().map(|l| l.each_ref().map(|f| f.len() - 1));
        assert_eq!(counts.collect::<Vec<_>>(), shapes);
        // The last layers stay single until the others catch up.
        let graded = pair_layers([vec![1., 1., 1., 1., 2., 4., 8.], vec![1.; 4], vec![1.; 4]]);
        assert_eq!(graded[0][0], [0, 2, 4, 5, 6, 7]);
        assert_eq!(graded[1][0], [0, 2, 4, 5]);
        assert_eq!(graded[2][0], [0, 2, 3]);
        // Extreme widths do not add levels without end.
        let steep = (0..60).map(|i| 1.5_f64.powi(i)).collect::<Vec<_>>();
        let levels = pair_layers([steep, vec![1.; 1000], vec![1.; 4]]);
        assert!(levels.len() <= GRADED_LEVELS + 10, "{}", levels.len());
    }

    #[test]
    fn uneven_layers_need_few_iterations_and_give_the_same_pressure() {
        use crate::{PressureSettings, PressureWorkspace};
        // Flat voxels far from a core of cubes, as in a stream around a wing.
        let steps = |n: usize, core: std::ops::Range<usize>| {
            let away =
                move |i: usize| core.start.saturating_sub(i) + (i + 1).saturating_sub(core.end);
            (0..n)
                .map(|i| 1.1_f64.powi(away(i) as i32))
                .collect::<Vec<_>>()
        };
        let widths = [steps(72, 28..44), steps(64, 24..40), vec![1.; 4]];
        let counts = widths.each_ref().map(Vec::len);
        let grid = GridGeometry::new(counts.map(|n| n as u64), [1.; 3], [0.; 3]).unwrap();
        // The conductance of a face goes into the density.
        let density = [0, 1, 2].map(|d| {
            let shape = grid.face_counts(Axis::ALL[d]);
            let mut out = vec![0.; shape.iter().product()];
            visit_cells(shape, |p, i| {
                let across = |a: usize| widths[a][p[a].min(counts[a] - 1)];
                let below = widths[d][p[d].saturating_sub(1)];
                let gap = 0.5 * (below + across(d));
                out[i] = gap / (across((d + 1) % 3) * across((d + 2) % 3));
            });
            out
        });
        let op = PressureOperator::with_periodic_face_densities(
            &grid,
            density.each_ref().map(Vec::as_slice),
            PeriodicAxes([false; 3]),
        )
        .unwrap();
        let mut weights = Axis::ALL.map(|axis| vec![0.0; grid.face_len(axis)]);
        let mut diagonal = vec![0.0; grid.cell_len()];
        let prepared = op
            .prepare_box(weights.each_mut().map(Vec::as_mut_slice), &mut diagonal)
            .unwrap();
        let mut rhs = vec![0.0; grid.cell_len()];
        (rhs[0], rhs[grid.cell_len() / 2 + 36]) = (1.0, -1.0);
        let settings = PressureSettings {
            relative_residual: 1e-11,
            absolute_residual: 0.0,
            divergence_limit: f64::MAX,
            max_iterations: 1000,
        };
        let mut solve = |graded: bool| {
            let mut workspace = PressureWorkspace::with_multigrid(&grid, 1 << 30).unwrap();
            if graded {
                let widths = widths.each_ref().map(Vec::as_slice);
                workspace.set_layer_widths(widths, 1 << 30).unwrap();
            }
            let report = workspace
                .solve_rhs(&prepared, &rhs, 1.0, settings, || false)
                .unwrap();
            let p = workspace.pressure();
            (report.iterations, p[7] - p[grid.cell_len() / 2])
        };
        let [(plain, p), (graded, q)] = [false, true].map(&mut solve);
        println!("{plain} and {graded} iterations");
        assert!(2 * graded < plain, "{graded} of {plain}");
        assert!((p - q).abs() < 1e-7 * p.abs(), "{p} and {q}");
    }

    #[test]
    fn a_solve_at_the_rounding_floor_stops_early() {
        use crate::{PressureError, PressureSettings, PressureWorkspace};
        let grid = GridGeometry::new([12; 3], [0.1; 3], [0.0; 3]).unwrap();
        let density = Axis::ALL.map(|axis| vec![1000.; grid.face_len(axis)]);
        let op = PressureOperator::with_periodic_face_densities(
            &grid,
            density.each_ref().map(Vec::as_slice),
            PeriodicAxes([false; 3]),
        )
        .unwrap();
        let mut weights = Axis::ALL.map(|axis| vec![0.0; grid.face_len(axis)]);
        let mut diagonal = vec![0.0; grid.cell_len()];
        let prepared = op
            .prepare_box(weights.each_mut().map(Vec::as_mut_slice), &mut diagonal)
            .unwrap();
        let mut rhs = vec![0.0; grid.cell_len()];
        (rhs[0], rhs[1000]) = (1.0, -1.0);
        let settings = PressureSettings {
            relative_residual: 1e-10,
            absolute_residual: 0.0,
            // No rounded pressure can satisfy this.
            divergence_limit: 1e-30,
            max_iterations: 5000,
        };
        let mut workspace = PressureWorkspace::with_multigrid(&grid, 1 << 30).unwrap();
        match workspace.solve_rhs(&prepared, &rhs, 1.0, settings, || false) {
            Err(PressureError::Breakdown { iteration }) => assert!(iteration < 200, "{iteration}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_solve_can_start_from_an_earlier_pressure() {
        use crate::{PressureSettings, PressureWorkspace};
        let grid = GridGeometry::new([12, 10, 8], [0.1; 3], [0.0; 3]).unwrap();
        let density = Axis::ALL.map(|axis| vec![1000.; grid.face_len(axis)]);
        for sealed in [true, false] {
            let mut op = PressureOperator::with_periodic_face_densities(
                &grid,
                density.each_ref().map(Vec::as_slice),
                PeriodicAxes([false; 3]),
            )
            .unwrap();
            if !sealed {
                op = op.with_open_faces(Some(OpenPressureBoundary {
                    profile: None,
                    pressure: [[None; 2], [None, Some(0.)], [None; 2]],
                    normal_velocity: [[0.; 2]; 3],
                }));
            }
            let mut weights = Axis::ALL.map(|axis| vec![0.0; grid.face_len(axis)]);
            let mut diagonal = vec![0.0; grid.cell_len()];
            let prepared = op
                .prepare_box(weights.each_mut().map(Vec::as_mut_slice), &mut diagonal)
                .unwrap();
            let mut rhs = vec![0.0; grid.cell_len()];
            (rhs[3], rhs[900]) = (1.0, -1.0);
            let settings = PressureSettings {
                relative_residual: 1e-9,
                absolute_residual: 0.0,
                divergence_limit: f64::MAX,
                max_iterations: 100,
            };
            let mut workspace = PressureWorkspace::with_multigrid(&grid, 1 << 30).unwrap();
            let mut solve = |start: Option<&[f64]>, rhs: &[f64]| {
                if let Some(earlier) = start {
                    workspace.start_from(earlier);
                }
                let report = workspace
                    .solve_rhs(&prepared, rhs, 1.0, settings, || false)
                    .unwrap();
                (workspace.pressure().to_vec(), report.iterations)
            };
            let (cold, full) = solve(None, &rhs);
            assert!(full > 5);
            // Neither the size nor, in a sealed box, the level matters.
            let level = if sealed { 7. } else { 0. };
            let earlier = cold.iter().map(|p| 3. * p + level).collect::<Vec<_>>();
            assert_eq!(solve(Some(&earlier), &rhs).1, 0);
            // The earlier pressure serves a single solve.
            assert_eq!(solve(None, &rhs), (cold.clone(), full));
            // A useless start does no harm.
            assert_eq!(
                solve(Some(&vec![0.; rhs.len()]), &rhs),
                (cold.clone(), full)
            );
            let mut changed = rhs.clone();
            (changed[3], changed[4]) = (0.99, 0.01);
            let (a, short) = solve(Some(&cold), &changed);
            let (b, long) = solve(None, &changed);
            assert!(short < long, "{short} and {long}");
            let size = b.iter().fold(0_f64, |m, p| m.max(p.abs()));
            for (a, b) in a.iter().zip(&b) {
                assert!((a - b).abs() < 1e-7 * size, "{a} and {b}");
            }
        }
    }
}
