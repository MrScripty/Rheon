//! Symmetric W-cycle for the integrated, variable-density voxel operator.
//! P assigns one pressure per 2x2x2 aggregate of fluid cells. Pᵀ sums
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
// constant transfers grows with the number of levels. More visits add little
// work, because a level has an eighth of the cells of the one above. On small
// levels the visits multiply faster than the cells shrink, so make only two.
//
// Equal visits keep the cycle symmetric. It also stays positive definite
// if every level below the first is visited an even number of times. Let the preconditioned
// spectrum of a level reach at most 1, which holds for the coarsest one. The
// scaled correction raises it to at most CORRECTION on the next level. The
// n visits map each value v to 1 - (1 - v)^n, which lies in (0, 1] for v < 2
// and even n. With single visits in between, the factors multiply beyond 2.
fn visits(cells: usize) -> usize {
    if cells < 1000 { 2 } else { 4 }
}

#[derive(Clone, Copy, Default)]
struct Row {
    lower: [f64; 3],
    boundary: f64,
    /// Inverse of the diagonal, or zero without any edge.
    inverse: f64,
}

struct Level {
    counts: [usize; 3],
    rows: Vec<Row>,
    rhs: Vec<f64>,
    x: Vec<f64>,
    work: Vec<f64>,
}

pub(super) struct Multigrid {
    pub(super) reference: usize,
    levels: Vec<Level>,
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
    let result: Result<(), std::convert::Infallible> = crate::parallel::try_for_each_chunk_mut(
        values,
        crate::observation::CalculationStage::Jacobi,
        2048,
        |start, values| {
            crate::parallel::for_each_row_mut(values, start, counts, |first, p, row| {
                for (i, value) in row.iter_mut().enumerate() {
                    update([p[0] + i, p[1], p[2]], first + i, value);
                }
                Ok(())
            })
        },
    );
    match result {
        Ok(()) => (),
        Err(never) => match never {},
    }
}

fn parent(counts: [usize; 3], p: [usize; 3]) -> usize {
    index(counts, p.map(|v| v / 2))
}

impl Multigrid {
    pub(super) fn minimum_bytes(counts: [usize; 3]) -> Option<usize> {
        shapes(counts).try_fold(0usize, |total, n| {
            let cells = n.into_iter().try_fold(1usize, usize::checked_mul)?;
            let data = cells.checked_mul(size_of::<Row>() + 3 * size_of::<f64>())?;
            total.checked_add(size_of::<Level>())?.checked_add(data)
        })
    }

    pub(super) fn new(counts: [usize; 3]) -> Result<Self, PressureError> {
        let mut levels = Vec::new();
        levels
            .try_reserve_exact(shapes(counts).count())
            .map_err(|_| PressureError::AllocationFailed)?;
        for counts in shapes(counts) {
            let cells = counts.iter().product();
            let mut rows = Vec::new();
            rows.try_reserve_exact(cells)
                .map_err(|_| PressureError::AllocationFailed)?;
            rows.resize(cells, Row::default());
            levels.push(Level {
                counts,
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
            first.rows[parent(first.counts, p)].boundary += weight;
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
        let row = &mut self.rows[parent(self.counts, p)];
        row.boundary += boundary;
        for d in 0..3 {
            // Skip edges inside one aggregate, including a collapsed seam.
            if p[d].is_multiple_of(2) && self.counts[d] > 1 {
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

    /// Integrated divergence of the pressure gradient in one cell.
    fn product(&self, p: [usize; 3], i: usize) -> f64 {
        let (n, rows, x) = (self.counts, &self.rows, &self.x);
        let stride = [1, n[0], n[0] * n[1]];
        // Gather the fluxes in the order in which a serial loop over the
        // cells would add each edge to both of its ends.
        let mut value = rows[i].boundary * x[i];
        for d in [2, 1, 0] {
            if p[d] + 1 == n[d] {
                let seam = i - p[d] * stride[d];
                value -= rows[seam].lower[d] * (x[seam] - x[i]);
            }
        }
        for d in 0..3 {
            let below = if p[d] == 0 {
                i + (n[d] - 1) * stride[d]
            } else {
                i - stride[d]
            };
            value += rows[i].lower[d] * (x[i] - x[below]);
        }
        for d in 0..3 {
            if p[d] + 1 < n[d] {
                let above = i + stride[d];
                value -= rows[above].lower[d] * (x[above] - x[i]);
            }
        }
        value
    }

    /// Set `work` from each cell, using the values of `x`.
    fn gather(&mut self, value: impl Fn(&Self, [usize; 3], usize) -> f64 + Sync) {
        let mut work = std::mem::take(&mut self.work);
        update_cells(self.counts, &mut work, |p, i, out| *out = value(self, p, i));
        self.work = work;
    }

    fn multiply(&mut self) {
        self.gather(Self::product);
    }

    /// Add the damped defect, divided by the diagonal, to some of the cells.
    /// All of them use old values, so an odd periodic axis may link two
    /// cells of one color.
    fn relax(&mut self, damping: f64, selected: impl Fn([usize; 3]) -> bool + Sync) {
        self.gather(|level, p, i| {
            let x = level.x[i];
            if selected(p) {
                x + damping * level.rows[i].inverse * (level.rhs[i] - level.product(p, i))
            } else {
                x
            }
        });
        std::mem::swap(&mut self.x, &mut self.work);
    }
}

/// Color of a cell on a checkerboard.
fn odd(p: [usize; 3]) -> bool {
    (p[0] + p[1] + p[2]) % 2 == 1
}

fn correct(counts: [usize; 3], rhs: &[f64], ax: &[f64], x: &mut [f64], levels: &mut [Level]) {
    let (level, rest) = levels
        .split_first_mut()
        .expect("voxel grids have at least four cells per axis");
    update_cells(level.counts, &mut level.rhs, |p, _, out| {
        let first = p.map(|v| 2 * v);
        let end: [usize; 3] = std::array::from_fn(|d| (first[d] + 2).min(counts[d]));
        let mut value = 0.0;
        for k in first[2]..end[2] {
            for j in first[1]..end[1] {
                for i in first[0]..end[0] {
                    let i = index(counts, [i, j, k]);
                    value += rhs[i] - ax[i];
                }
            }
        }
        *out = value;
    });
    // The first sweep starts from zero.
    let coarsest = rest.is_empty();
    let (coarse, rows) = (&level.rhs, &level.rows);
    update_cells(level.counts, &mut level.x, |p, i, v| {
        *v = match (coarsest, odd(p)) {
            (true, _) => DAMPING * rows[i].inverse * coarse[i],
            (false, false) => rows[i].inverse * coarse[i],
            (false, true) => 0.0,
        };
    });
    if coarsest {
        // A fixed count keeps the preconditioner linear even for a singular
        // sealed box. The incoming residual lies in its compatible subspace.
        for _ in 1..COARSE_SWEEPS {
            level.relax(DAMPING, |_| true);
        }
    } else {
        level.relax(1.0, odd);
        for _ in 0..visits(level.x.len()) {
            level.multiply();
            correct(level.counts, &level.rhs, &level.work, &mut level.x, rest);
        }
        level.relax(1.0, odd);
        level.relax(1.0, |p| !odd(p));
    }
    let (coarse, values) = (level.counts, &level.x);
    update_cells(counts, x, |p, _, v| {
        *v += CORRECTION * values[parent(coarse, p)];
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

    #[test]
    fn a_cycle_with_four_visits_is_symmetric_and_positive() {
        // An odd periodic axis links cells of one color across its seam.
        let grid = GridGeometry::new([25, 24, 23], [0.1; 3], [0.0; 3]).unwrap();
        let n = grid.cell_len();
        let density = Axis::ALL.map(|axis| {
            (0..grid.face_len(axis))
                .map(|i| if i % 11 < 5 { 1.2 } else { 1000. })
                .collect::<Vec<_>>()
        });
        let op = PressureOperator::with_periodic_face_densities(
            &grid,
            density.each_ref().map(Vec::as_slice),
            PeriodicAxes([true, false, false]),
        )
        .unwrap();
        let mut weights = Axis::ALL.map(|axis| vec![0.0; grid.face_len(axis)]);
        let mut diagonal = vec![0.0; n];
        let prepared = op
            .prepare_box(weights.each_mut().map(Vec::as_mut_slice), &mut diagonal)
            .unwrap();
        let mut mg = Multigrid::new(grid.counts()).unwrap();
        mg.prepare(&prepared).unwrap();
        assert_eq!(visits(mg.levels[0].x.len()), 4);
        assert_eq!(visits(mg.levels[1].x.len()), 2);
        let mut cycle = |seed: usize| {
            let mut r = (0..n)
                .map(|i| ((i * seed) % 23) as f64 - 11.0)
                .collect::<Vec<_>>();
            r[mg.reference] = 0.0;
            let mut x = vec![0.0; n];
            mg.apply(&prepared, &mut r, &mut x, &mut vec![0.0; n])
                .unwrap();
            (r, x)
        };
        let (r, x) = cycle(5);
        let (s, y) = cycle(13);
        let dot = |a: &[f64], b: &[f64]| compensated_sum(a.iter().zip(b).map(|(a, b)| a * b));
        assert!(dot(&r, &x) > 0.0 && dot(&s, &y) > 0.0);
        assert!((dot(&r, &y) - dot(&s, &x)).abs() < 1e-11 * dot(&r, &x));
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
}
