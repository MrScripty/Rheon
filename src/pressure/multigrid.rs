//! Symmetric W-cycle for the integrated, variable-density voxel operator.
//! P assigns one pressure per 2x2x2 aggregate of fluid cells. Layers that are
//! already wide for a level stay single, see [pair_layers]. Pᵀ sums
//! integrated residuals. In PᵀAP internal edges cancel and every crossing
//! edge retains its original conductance, including periodic seam edges.
//! Full cells inside a solid have no transfer and no incident edges.
//!
//! The cycle only prepares search directions. It works in single precision and
//! leaves out what the operator adds at cut cells. The solver around it
//! applies the whole operator in double precision.
//!
//! Every level relaxes the cells of a checkerboard, one color after the other,
//! and in reverse order on the way back. The two colors are separate arrays. A
//! cell only has neighbors of the other color, so a color can be updated in
//! place, by whole rows and by all threads.
use super::{PressureError, PressureOperator, block_sum};
use crate::Axis;
use crate::parallel::{for_each_row_of, maximum};

/// Sweeps in each order on the coarsest level.
const COARSE_SWEEPS: usize = 3;
// Piecewise constant prolongation concentrates the gradient on one face
// in two. A positive correction scale preserves symmetry and definiteness.
const CORRECTION: f32 = 1.7;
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

/// One value per cell, by color. Row `r` = j + ny k of a color holds the cells
/// i = 2 h + s of that row with s = (j + k + color) mod 2, from index
/// 1 + r (half + 1) on. A zero before and after each row stands for the missing
/// neighbors.
type Colors = [Vec<f32>; 2];

/// An edge between the first and the last layer of a periodic axis.
#[derive(Clone, Copy)]
struct Seam {
    /// Color and index of both cells.
    ends: [(usize, usize); 2],
    weight: f32,
}

struct Level {
    counts: [usize; 3],
    /// Cells of one color in a row, including one that may not exist.
    half: usize,
    /// How the layers of this level hold those of the finer one.
    layers: Option<[Layers; 3]>,
    /// Conductance towards the lower neighbor along each axis.
    lower: [Colors; 3],
    diagonal: Colors,
    /// Inverse of the diagonal, or zero without any edge.
    inverse: Colors,
    rhs: Colors,
    x: Colors,
    residual: Colors,
    /// Edges across seams. A sweep uses the old values at their other ends,
    /// which may have the same color.
    seams: Vec<Seam>,
    /// Conductances of neighbors that do not exist.
    none: Vec<f32>,
}

pub(super) struct Multigrid {
    pub(super) reference: usize,
    levels: Vec<Level>,
    /// Inverse of the unit in which the levels hold conductances.
    scale: f64,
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

/// Arrays of one value per cell in each level.
const FIELDS: usize = 8;

fn half(nx: usize) -> usize {
    nx.div_ceil(2)
}

/// Length of the array of one color.
fn color_len([nx, ny, nz]: [usize; 3]) -> Option<usize> {
    let rows = ny.checked_mul(nz)?;
    (half(nx) + 1).checked_mul(rows)?.checked_add(1)
}

fn allocate(len: usize) -> Result<Vec<f32>, PressureError> {
    let mut out = Vec::new();
    out.try_reserve_exact(len)
        .map_err(|_| PressureError::AllocationFailed)?;
    out.resize(len, 0.);
    Ok(out)
}

impl Multigrid {
    pub(super) fn minimum_bytes(counts: [usize; 3]) -> Option<usize> {
        let mut finer = [0; 3];
        std::iter::once(counts)
            .chain(shapes(counts))
            .try_fold(0usize, |total, n| {
                // The first finer layer of each layer, the end and all parents.
                let layers = if finer == [0; 3] {
                    0
                } else {
                    n.iter().chain(&finer).sum::<usize>() + 3
                };
                finer = n;
                let values = color_len(n)?.checked_mul(2 * FIELDS)?;
                let values = values.checked_add(half(n[0]))?;
                total
                    .checked_add(size_of::<Level>() + layers * size_of::<u32>())?
                    .checked_add(values.checked_mul(size_of::<f32>())?)
            })
    }

    pub(super) fn new(counts: [usize; 3]) -> Result<Self, PressureError> {
        Self::with_layers(counts.map(|n| vec![1.; n]))
    }

    /// For layers of different widths, see [pair_layers].
    pub(super) fn with_layers(widths: [Vec<f64>; 3]) -> Result<Self, PressureError> {
        let finest = widths.each_ref().map(Vec::len);
        let pairs = pair_layers(widths);
        let mut levels = Vec::new();
        levels
            .try_reserve_exact(pairs.len() + 1)
            .map_err(|_| PressureError::AllocationFailed)?;
        levels.push(Level::new(finest, None)?);
        for first in pairs {
            let layers = first.map(Layers::new);
            let counts = layers.each_ref().map(Layers::len);
            levels.push(Level::new(counts, Some(layers))?);
        }
        Ok(Self {
            levels,
            reference: 0,
            scale: 1.,
        })
    }

    pub(super) fn allocated_bytes(&self) -> Result<usize, PressureError> {
        let mut total = self.levels.capacity() * size_of::<Level>();
        for level in &self.levels {
            let layers = level.layers.iter().flatten();
            let layers = layers.map(|l| (l.first.len() + l.parent.len()) * size_of::<u32>());
            let values = level.fields().map(|v| v.capacity() * size_of::<f32>());
            let seams = level.seams.capacity() * size_of::<Seam>();
            let none = level.none.capacity() * size_of::<f32>();
            for bytes in layers.chain(values).chain([seams, none]) {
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
        let diagonal = op.prepared_diagonal()?;
        let largest = maximum(0., diagonal.len(), |i| diagonal[i]);
        self.scale = if largest > 0. { 1. / largest } else { 1. };
        if !self.scale.is_normal() {
            return Err(PressureError::Breakdown { iteration: 0 });
        }
        let (finest, rest) = self
            .levels
            .split_first_mut()
            .ok_or(PressureError::InvalidSettings)?;
        finest.load_edges(op, self.scale)?;
        let mut previous = finest;
        for next in rest {
            next.gather_edges(previous)?;
            previous = next;
        }
        Ok(())
    }

    pub(super) fn apply(
        &mut self,
        op: &PressureOperator<'_>,
        rhs: &mut [f64],
        x: &mut [f64],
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
        let finest = &mut self.levels[0];
        let cells = finest.counts.iter().product::<usize>();
        if rhs.len() != cells || x.len() != cells {
            return Err(crate::OperatorError::LengthMismatch.into());
        }
        let values = &*rhs;
        let largest = maximum(0., cells, |i| values[i].abs());
        if !largest.is_finite() {
            return Err(PressureError::Breakdown { iteration: 0 });
        }
        if largest == 0. {
            x.fill(0.);
            return Ok(());
        }
        // Single precision has little room for physical units.
        finest.load_rhs(rhs, 1. / largest);
        correct(&mut self.levels, 1);
        let finest = &self.levels[0];
        let unit = largest * self.scale;
        let shift = if gauge {
            rhs[self.reference] = 0.0;
            finest.value(&finest.x, self.reference)
        } else {
            0.
        };
        finest.store(x, |value| f64::from(value - shift) * unit);
        op.clear_solid_pressure(x);
        Ok(())
    }
}

/// Solve for the pressure of the first level from its RHS, starting at zero.
fn correct(levels: &mut [Level], visits: usize) {
    let (level, rest) = levels
        .split_first_mut()
        .expect("every grid has a coarsest level");
    if rest.is_empty() {
        // A fixed count keeps the preconditioner linear even for a singular
        // sealed box. The incoming residual lies in its compatible subspace.
        level.x.iter_mut().for_each(|x| x.fill(0.));
        for order in [[0, 1], [1, 0]] {
            for color in [order; COARSE_SWEEPS].into_iter().flatten() {
                level.relax(color);
            }
        }
        return;
    }
    // The first color starts from zero and has no neighbors yet.
    level.start();
    level.relax(1);
    for visit in 0..visits {
        // Right after its sweep the last color has no residual.
        let whole = visit > 0 || !level.seams.is_empty();
        level.find_residual(0);
        if whole {
            level.find_residual(1);
        }
        rest[0].restrict(level, whole);
        correct(rest, VISITS);
        // The next sweep replaces that color.
        let whole = visit + 1 < visits || !level.seams.is_empty();
        level.prolong(0, &rest[0]);
        if whole {
            level.prolong(1, &rest[0]);
        }
    }
    level.relax(1);
    level.relax(0);
}

/// Neighbors of the cells of one color in a row and the conductances of the
/// edges to them.
struct Links<'a> {
    x: [&'a [f32]; 6],
    weights: [&'a [f32]; 6],
}

impl Links<'_> {
    #[inline(always)]
    fn flow(&self, i: usize) -> f32 {
        let ([a, b, c, d, e, f], [p, q, r, s, t, u]) = (self.x, self.weights);
        ((p[i] * a[i] + q[i] * b[i]) + (r[i] * c[i] + s[i] * d[i])) + (t[i] * e[i] + u[i] * f[i])
    }
}

impl Level {
    fn new(counts: [usize; 3], layers: Option<[Layers; 3]>) -> Result<Self, PressureError> {
        let len = color_len(counts).ok_or(PressureError::AllocationFailed)?;
        let field = || Ok::<Colors, PressureError>([allocate(len)?, allocate(len)?]);
        Ok(Self {
            counts,
            half: half(counts[0]),
            layers,
            lower: [field()?, field()?, field()?],
            diagonal: field()?,
            inverse: field()?,
            rhs: field()?,
            x: field()?,
            residual: field()?,
            seams: Vec::new(),
            none: allocate(half(counts[0]))?,
        })
    }

    fn fields(&self) -> impl Iterator<Item = &Vec<f32>> {
        let single = [
            &self.diagonal,
            &self.inverse,
            &self.rhs,
            &self.x,
            &self.residual,
        ];
        self.lower.iter().chain(single).flatten()
    }

    fn stride(&self) -> usize {
        self.half + 1
    }

    /// Index of the first cell of a row.
    fn first(&self, row: usize) -> usize {
        1 + row * self.stride()
    }

    /// Color and index of a cell.
    fn place(&self, [i, j, k]: [usize; 3]) -> (usize, usize) {
        let row = j + self.counts[1] * k;
        ((i + j + k) % 2, self.first(row) + i / 2)
    }

    /// Value of a cell by its index in storage order.
    fn value(&self, field: &Colors, cell: usize) -> f32 {
        let [nx, ny, _] = self.counts;
        let (color, i) = self.place([cell % nx, cell / nx % ny, cell / (nx * ny)]);
        field[color][i]
    }

    /// Position of the first cell of a color along its row.
    fn shift(&self, color: usize, row: usize) -> usize {
        let ny = self.counts[1];
        (row % ny + row / ny + color) % 2
    }

    /// Call `change` for the cells of a color in each row.
    fn rows(&self, values: &mut [f32], change: impl Fn(usize, &mut [f32]) + Sync) {
        for_each_row_of(&mut values[1..], self.stride(), |row, values| {
            change(row, &mut values[..self.half]);
        });
    }

    /// The part of a field that belongs to a row.
    fn row<'a>(&self, values: &'a [f32], row: usize) -> &'a [f32] {
        &values[self.first(row)..][..self.half]
    }

    fn links<'a>(&'a self, x: &'a [f32], color: usize, row: usize) -> Links<'a> {
        let [_, ny, nz] = self.counts;
        let other = 1 - color;
        let shift = self.shift(color, row);
        let first = self.first(row);
        let (j, k) = (row % ny, row / ny);
        let at = |values: &'a [f32], first: usize| &values[first..][..self.half];
        // Rows without a neighbor find any values with zero conductance.
        let below = |lies: bool, step: usize| if lies { row - step } else { row };
        let above = |lies: bool, step: usize| if lies { row + step } else { row };
        let [down, back] = [below(j > 0, 1), below(k > 0, ny)];
        let [up, front] = [above(j + 1 < ny, 1), above(k + 1 < nz, ny)];
        let upper = |d: usize, next: usize| {
            if next == row {
                &self.none[..]
            } else {
                self.row(&self.lower[d][other], next)
            }
        };
        Links {
            x: [
                at(x, first + shift - 1),
                at(x, first + shift),
                self.row(x, down),
                self.row(x, up),
                self.row(x, back),
                self.row(x, front),
            ],
            weights: [
                self.row(&self.lower[0][color], row),
                at(&self.lower[0][other], first + shift),
                self.row(&self.lower[1][color], row),
                upper(1, up),
                self.row(&self.lower[2][color], row),
                upper(2, front),
            ],
        }
    }

    /// Flows across seams into cells of a color.
    fn across(&self, color: usize) -> Vec<(usize, f32)> {
        let ends = |seam: &Seam| {
            let [a, b] = seam.ends;
            [(a, b, seam.weight), (b, a, seam.weight)]
        };
        self.seams
            .iter()
            .flat_map(ends)
            .filter(|(to, _, _)| to.0 == color)
            .map(|(to, from, weight)| (to.1, weight * self.x[from.0][from.1]))
            .collect()
    }

    /// Solve each equation of the first color without its neighbors.
    fn start(&mut self) {
        let mut x = std::mem::take(&mut self.x[0]);
        self.rows(&mut x, |row, x| {
            let inverse = self.row(&self.inverse[0], row);
            let rhs = self.row(&self.rhs[0], row);
            for ((x, inverse), rhs) in x.iter_mut().zip(inverse).zip(rhs) {
                *x = inverse * rhs;
            }
        });
        self.x[0] = x;
        if !self.seams.is_empty() {
            self.x[1].fill(0.);
        }
    }

    /// Solve each equation of one color for its own pressure.
    fn relax(&mut self, color: usize) {
        let across = self.across(color);
        let mut x = std::mem::take(&mut self.x[color]);
        self.rows(&mut x, |row, x| {
            let n = x.len();
            let links = self.links(&self.x[1 - color], color, row);
            let inverse = &self.row(&self.inverse[color], row)[..n];
            let rhs = &self.row(&self.rhs[color], row)[..n];
            for i in 0..n {
                x[i] = inverse[i] * (rhs[i] + links.flow(i));
            }
        });
        for (i, flow) in across {
            x[i] += self.inverse[color][i] * flow;
        }
        self.x[color] = x;
    }

    fn find_residual(&mut self, color: usize) {
        let across = self.across(color);
        let mut residual = std::mem::take(&mut self.residual[color]);
        self.rows(&mut residual, |row, residual| {
            let n = residual.len();
            let links = self.links(&self.x[1 - color], color, row);
            let diagonal = &self.row(&self.diagonal[color], row)[..n];
            let rhs = &self.row(&self.rhs[color], row)[..n];
            let x = &self.row(&self.x[color], row)[..n];
            for i in 0..n {
                residual[i] = (rhs[i] - diagonal[i] * x[i]) + links.flow(i);
            }
        });
        for (i, flow) in across {
            residual[i] += flow;
        }
        self.residual[color] = residual;
    }

    /// Sum a field of the finer level over the cells of each cell of `color`.
    /// Leave out the second color of the finer level unless `whole`.
    fn sum_children(
        &self,
        finer: &Level,
        field: &Colors,
        whole: bool,
        color: usize,
        out: &mut [f32],
    ) {
        let layers = self.layers.as_ref().expect("a coarser level has layers");
        let ny = self.counts[1];
        self.rows(out, |row, out| {
            let [j, k] = [layers[1].children(row % ny), layers[2].children(row / ny)];
            let mut rows: [Option<(&[f32], usize)>; 8] = [None; 8];
            let fine = k.flat_map(|k| j.clone().map(move |j| (j, k)));
            for (slot, (j, k)) in rows.as_chunks_mut::<2>().0.iter_mut().zip(fine) {
                let row = j + finer.counts[1] * k;
                for color in 0..1 + usize::from(whole) {
                    let shift = finer.shift(color, row);
                    slot[color] = Some((finer.row(&field[color], row), shift));
                }
            }
            let shift = self.shift(color, row);
            for (h, out) in out.iter_mut().enumerate() {
                let i = 2 * h + shift;
                if i >= self.counts[0] {
                    continue;
                }
                let children = layers[0].children(i);
                let mut sum = 0.;
                if children.len() == 2 {
                    // One of both has this color.
                    for (values, shift) in rows.iter().flatten() {
                        sum += values[(children.start + 1 - shift) / 2];
                    }
                } else {
                    for (values, shift) in rows.iter().flatten() {
                        if children.start % 2 == *shift {
                            sum += values[children.start / 2];
                        }
                    }
                }
                *out = sum;
            }
        });
    }

    /// Set the RHS to the residual of the finer level.
    fn restrict(&mut self, finer: &Level, whole: bool) {
        for color in 0..2 {
            let mut rhs = std::mem::take(&mut self.rhs[color]);
            self.sum_children(finer, &finer.residual, whole, color, &mut rhs);
            self.rhs[color] = rhs;
        }
    }

    /// Add the pressure of the coarser level to the cells of one color.
    fn prolong(&mut self, color: usize, coarser: &Level) {
        let layers = coarser.layers.as_ref().expect("a coarser level has layers");
        let [nx, ny, _] = self.counts;
        let mut x = std::mem::take(&mut self.x[color]);
        self.rows(&mut x, |row, x| {
            let [j, k] = [layers[1].parent[row % ny], layers[2].parent[row / ny]];
            let [j, k] = [j, k].map(|v| v as usize);
            let coarse = j + coarser.counts[1] * k;
            let values = coarser.x.each_ref().map(|x| coarser.row(x, coarse));
            let shift = self.shift(color, row);
            let parents = &layers[0].parent[shift.min(nx)..];
            for (x, &parent) in x.iter_mut().zip(parents.iter().step_by(2)) {
                let i = parent as usize;
                *x += CORRECTION * values[(i + j + k) % 2][i / 2];
            }
        });
        self.x[color] = x;
    }

    fn load_rhs(&mut self, values: &[f64], scale: f64) {
        let nx = self.counts[0];
        for color in 0..2 {
            let mut rhs = std::mem::take(&mut self.rhs[color]);
            self.rows(&mut rhs, |row, rhs| {
                let values = &values[nx * row..][..nx];
                let values = values[self.shift(color, row).min(nx)..].iter().step_by(2);
                for (rhs, value) in rhs.iter_mut().zip(values) {
                    *rhs = (value * scale) as f32;
                }
            });
            self.rhs[color] = rhs;
        }
    }

    /// Write the pressure in storage order.
    fn store(&self, out: &mut [f64], convert: impl Fn(f32) -> f64 + Sync) {
        let nx = self.counts[0];
        for_each_row_of(out, nx, |row, out| {
            for color in 0..2 {
                let x = self.row(&self.x[color], row);
                let shift = self.shift(color, row).min(nx);
                for (out, &x) in out[shift..].iter_mut().step_by(2).zip(x) {
                    *out = convert(x);
                }
            }
        });
    }

    /// Take the conductances of the finest level from the operator.
    fn load_edges(&mut self, op: &PressureOperator<'_>, scale: f64) -> Result<(), PressureError> {
        let (weights, periodic) = op.box_weights()?;
        let grid = op.geometry();
        let [nx, ny, nz] = self.counts;
        self.seams.clear();
        for (d, axis) in Axis::ALL.into_iter().enumerate() {
            for color in 0..2 {
                let mut lower = std::mem::take(&mut self.lower[d][color]);
                self.rows(&mut lower, |row, lower| {
                    let p = [0, row % ny, row / ny];
                    lower.fill(0.);
                    if d > 0 && p[d] == 0 {
                        return;
                    }
                    let shift = self.shift(color, row).min(nx);
                    let weights = &weights[d][grid.face_unchecked(axis, p)..][..nx];
                    let weights = weights[shift..].iter().step_by(2);
                    for (lower, weight) in lower.iter_mut().zip(weights) {
                        *lower = (weight * scale) as f32;
                    }
                    if d == 0 && shift == 0 {
                        lower[0] = 0.;
                    }
                });
                self.lower[d][color] = lower;
            }
            if !periodic[d] {
                continue;
            }
            let mut dims = [nx, ny, nz];
            dims[d] = 1;
            for k in 0..dims[2] {
                for j in 0..dims[1] {
                    for i in 0..dims[0] {
                        let low = [i, j, k];
                        let mut high = low;
                        high[d] = self.counts[d] - 1;
                        let weight = weights[d][grid.face_unchecked(axis, low)] * scale;
                        if weight != 0. && low != high {
                            let ends = [low, high].map(|p| self.place(p));
                            self.push_seam(Seam {
                                ends,
                                weight: weight as f32,
                            })?;
                        }
                    }
                }
            }
        }
        // The residual holds the conductances to open ends for now.
        self.residual.iter_mut().for_each(|v| v.fill(0.));
        op.pressure_faces(|cell, weight, _| {
            let (color, i) = self.place([cell % nx, cell / nx % ny, cell / (nx * ny)]);
            self.residual[color][i] += (weight * scale) as f32;
            Ok(())
        })?;
        self.finish()
    }

    fn push_seam(&mut self, seam: Seam) -> Result<(), PressureError> {
        self.seams
            .try_reserve(1)
            .map_err(|_| PressureError::AllocationFailed)?;
        self.seams.push(seam);
        Ok(())
    }

    /// Take the conductances from the finer level.
    fn gather_edges(&mut self, finer: &Level) -> Result<(), PressureError> {
        let layers = self.layers.take().expect("a coarser level has layers");
        let ny = self.counts[1];
        for color in 0..2 {
            for d in 0..3 {
                let mut lower = std::mem::take(&mut self.lower[d][color]);
                self.rows(&mut lower, |row, lower| {
                    let shift = self.shift(color, row);
                    for (h, lower) in lower.iter_mut().enumerate() {
                        let p = [2 * h + shift, row % ny, row / ny];
                        *lower = 0.;
                        if p[0] >= self.counts[0] || p[d] == 0 {
                            continue;
                        }
                        // Only the edges of the first layer leave the cell.
                        let mut children = [0, 1, 2].map(|a| layers[a].children(p[a]));
                        children[d].end = children[d].start + 1;
                        let [x, y, z] = children;
                        for k in z {
                            for j in y.clone() {
                                for i in x.clone() {
                                    let (color, at) = finer.place([i, j, k]);
                                    *lower += finer.lower[d][color][at];
                                }
                            }
                        }
                    }
                });
                self.lower[d][color] = lower;
            }
        }
        self.seams.clear();
        let mut seams = finer
            .seams
            .iter()
            .map(|seam| {
                let ends = seam.ends.map(|(color, at)| {
                    let (row, h) = ((at - 1) / finer.stride(), (at - 1) % finer.stride());
                    let i = 2 * h + finer.shift(color, row);
                    let p = [i, row % finer.counts[1], row / finer.counts[1]];
                    self.place([0, 1, 2].map(|d| layers[d].parent[p[d]] as usize))
                });
                (ends, seam.weight)
            })
            .filter(|(ends, _)| ends[0] != ends[1])
            .collect::<Vec<_>>();
        seams.sort_by_key(|&(ends, _)| ends);
        for (ends, weight) in seams {
            match self.seams.last_mut() {
                Some(last) if last.ends == ends => last.weight += weight,
                _ => self.push_seam(Seam { ends, weight })?,
            }
        }
        self.layers = Some(layers);
        // The finer level still holds its conductances to open ends.
        for color in 0..2 {
            let mut open = std::mem::take(&mut self.residual[color]);
            self.sum_children(finer, &finer.residual, true, color, &mut open);
            self.residual[color] = open;
        }
        self.finish()
    }

    /// Find the diagonal from all edges. The residual holds those to open ends.
    fn finish(&mut self) -> Result<(), PressureError> {
        let ones = |values: &Vec<f32>| vec![1.; values.len()]; // only here
        let ones = ones(&self.x[0]);
        for color in 0..2 {
            let mut diagonal = std::mem::take(&mut self.diagonal[color]);
            self.rows(&mut diagonal, |row, diagonal| {
                let links = self.links(&ones, color, row);
                let open = self.row(&self.residual[color], row);
                for (i, (diagonal, open)) in diagonal.iter_mut().zip(open).enumerate() {
                    *diagonal = open + links.flow(i);
                }
            });
            self.diagonal[color] = diagonal;
        }
        for seam in &self.seams {
            for (color, i) in seam.ends {
                self.diagonal[color][i] += seam.weight;
            }
        }
        for (inverse, diagonal) in self.inverse.iter_mut().zip(&self.diagonal) {
            for (inverse, &d) in inverse.iter_mut().zip(diagonal) {
                if !d.is_finite() || d < 0.0 {
                    return Err(PressureError::Breakdown { iteration: 0 });
                }
                *inverse = if d > 0.0 { 1.0 / d } else { 0.0 };
                // The inverse of a tiny value may not be finite.
                if !inverse.is_finite() {
                    *inverse = 0.;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::compensated_sum;
    use super::*;
    use crate::{
        Axis, GridGeometry, SolidMask, operator::OpenPressureBoundary, periodic::PeriodicAxes,
        solid_mask::SolidView,
    };

    fn index([nx, ny, _]: [usize; 3], [i, j, k]: [usize; 3]) -> usize {
        i + nx * (j + ny * k)
    }

    fn visit_cells(counts: [usize; 3], mut visit: impl FnMut([usize; 3], usize)) {
        let [nx, ny, nz] = counts;
        for k in 0..nz {
            for j in 0..ny {
                for i in 0..nx {
                    visit([i, j, k], index(counts, [i, j, k]));
                }
            }
        }
    }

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
            let scale = mg.scale;
            for (depth, level) in mg.levels.iter_mut().enumerate() {
                let counts = level.counts;
                let value = |i: usize| (i % 7) as f64 - 4.0;
                visit_cells(counts, |p, i| {
                    let (color, at) = level.place(p);
                    level.x[color][at] = value(i) as f32;
                    level.rhs[color][at] = 0.;
                });
                level.find_residual(0);
                level.find_residual(1);
                // The same through the operator on the voxels.
                let mut values = vec![0.0; n];
                let mut expected = vec![0.0; counts.iter().product()];
                let mut product = vec![0.0; n];
                let map = |p: [usize; 3]| index(counts, p.map(|v| v >> depth));
                visit_cells(grid.counts(), |p, i| {
                    if !mask.contains_cell(p) {
                        values[i] = value(map(p));
                    }
                });
                op.apply_full(&values, &mut product).unwrap();
                visit_cells(grid.counts(), |p, i| expected[map(p)] += product[i] * scale);
                for (i, expected) in expected.into_iter().enumerate() {
                    let found = -f64::from(level.value(&level.residual, i));
                    let error = (found - expected).abs();
                    assert!(
                        error < 2e-5,
                        "level {depth}, cell {i}: {found} vs {expected}"
                    );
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
                mg.apply(&prepared, &mut r, &mut x).unwrap();
                (r, x)
            };
            let (r, x) = cycle(5usize);
            let (s, y) = cycle(13usize);
            let dot = |a: &[f64], b: &[f64]| compensated_sum(a.iter().zip(b).map(|(a, b)| a * b));
            assert!(dot(&r, &x) > 0.0 && dot(&s, &y) > 0.0);
            let sides = [dot(&r, &y), dot(&s, &x)];
            let size = (dot(&r, &x) * dot(&s, &y)).sqrt();
            assert!(
                (sides[0] - sides[1]).abs() < 1e-5 * size,
                "{sides:?} of {size}"
            );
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
                assert!(mg.levels[1].x[0].len() >= 8 * 1024);
                let mut r = (0..n)
                    .map(|i| ((i * 5) % 23) as f64 / 7.0 - 1.5)
                    .collect::<Vec<_>>();
                let mut x = vec![0.0; n];
                mg.apply(&prepared, &mut r, &mut x).unwrap();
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
