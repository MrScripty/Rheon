//! For the physical panel graph L, P copies each Cartesian pressure to
//! all of its wet parts. Columns of Z span the remaining pressure jumps.
//! The block system on [P Z] has A = PᵀLP, B = PᵀLZ and D = ZᵀLZ.
//! A is the ordinary MAC graph with the panel conductances summed.
//! Factor D = H Hᵀ separately in each connected group of active jumps.
//! E = B H⁻ᵀ gives the reduced operator A − E Eᵀ. Columns of E are
//! stored as edge differences, so a constant pressure has zero effect.
mod block;
mod connectivity;
#[cfg(test)]
mod tests;

use super::coupling::{Motion, PartColumns};
use super::graph::{Graph, Panel, Row};
use super::{Budget, Error, MAX_PARTS, Parts, checked, divide, multiply, sum};
#[cfg(any(
    test,
    all(feature = "cuda", target_os = "linux", target_arch = "x86_64")
))]
use crate::operator::LowRank;
use crate::operator::{OperatorError, PressureElimination};
use crate::voxel_material::sum_checked;

pub(super) struct Elimination<'a> {
    rows: &'a [Row],
    blocks: Vec<Block>,
}

#[derive(Clone, Default)]
struct Block {
    size: usize,
    width: usize,
    indices: Vec<usize>,
    pairs: Vec<[usize; 2]>,
    columns: Vec<f64>,
    lower: Vec<f64>,
    source: Vec<f64>,
}

impl Row {
    // Weighted Helmert contrasts. Contrast k is the pressure of the next
    // occupied part minus the degree-weighted mean of the preceding parts.
    // The columns are mutually orthogonal in the degree metric, even when
    // a tiny sliver has much less conductance than the rest of the cell.
    fn contrasts(&mut self) -> Result<(), Error> {
        self.jumps = 0;
        self.share = [0.; MAX_PARTS];
        self.basis = [[0.; MAX_PARTS]; MAX_PARTS - 1];
        let mut prefix = 0.;
        for (part, &w) in self.degree.iter().enumerate() {
            if self.volume[part] == 0. {
                if w != 0. || self.balance[part] != 0. {
                    return Err(Error::GeometryMismatch);
                }
                continue;
            }
            if w <= 0. {
                return Err(Error::DisconnectedFluid);
            }
            let total = checked(prefix + w)?;
            if prefix > 0. {
                let vector = &mut self.basis[self.jumps];
                let before = -divide(w, total)?;
                for (v, &volume) in vector[..part].iter_mut().zip(&self.volume) {
                    if volume > 0. {
                        *v = before;
                    }
                }
                vector[part] = divide(prefix, total)?;
                self.jumps += 1;
            }
            prefix = total;
        }
        if prefix > 0. {
            for (f, &w) in self.share.iter_mut().zip(&self.degree) {
                *f = divide(w, prefix)?;
            }
        }
        Ok(())
    }
}

fn group(rows: &[Row], panel: &Panel) -> Option<usize> {
    panel.ports.iter().filter_map(|p| p.index).find_map(|i| {
        let r = &rows[i];
        (r.jumps > 0).then_some(r.cluster)
    })
}

impl<'a> Elimination<'a> {
    pub(super) fn new(
        graph: &'a mut Graph,
        dt: f64,
        budget: &mut Budget,
        cancel: &mut impl FnMut() -> bool,
    ) -> Result<Self, Error> {
        let Graph { rows, panels } = graph;
        for (i, row) in rows.iter_mut().enumerate() {
            if i % 1024 == 0 && cancel() {
                return Err(Error::Cancelled);
            }
            row.contrasts()?;
        }
        let count = connectivity::clusters(rows, panels, budget, cancel)?;
        let mut blocks = budget.array::<Block>(count)?;
        for row in rows.iter_mut().filter(|r| r.jumps > 0) {
            let block = &mut blocks[row.cluster];
            row.local = block.size;
            block.size = block
                .size
                .checked_add(row.jumps)
                .ok_or(Error::CapacityOverflow)?;
        }
        for panel in panels
            .iter()
            .filter(|p| p.weight > 0. && p.cartesian.is_some())
        {
            if let Some(k) = group(rows, panel) {
                blocks[k].width += 1;
            }
        }
        for block in &mut blocks {
            if cancel() {
                return Err(Error::Cancelled);
            }
            block.allocate(budget)?;
        }
        for (i, row) in rows.iter().enumerate().filter(|(_, r)| r.jumps > 0) {
            let block = &mut blocks[row.cluster];
            for (k, z) in row.basis[..row.jumps].iter().enumerate() {
                let j = row.local + k;
                block.indices[j] = i;
                let source = sum_checked(z.iter().zip(row.balance).map(|(&u, b)| multiply(u, b)))?;
                block.source[j] = divide(source, dt)?;
            }
        }
        for (i, panel) in panels.iter().enumerate() {
            if i % 1024 == 0 && cancel() {
                return Err(Error::Cancelled);
            }
            if panel.weight > 0.
                && let Some(k) = group(rows, panel)
            {
                blocks[k].assemble(rows, panel)?;
            }
        }
        for block in &mut blocks {
            block.factor(cancel)?;
        }
        Ok(Self { rows, blocks })
    }

    pub(super) fn reduce(&self, rhs: &mut [f64]) -> Result<(), Error> {
        for block in &self.blocks {
            for (j, &b) in block.source.iter().enumerate() {
                block.subtract(j, b, rhs)?;
            }
        }
        Ok(())
    }

    /// Forward-substitute the body columns: h = H⁻¹ZᵀG for each jump,
    /// in block order. Pass the result back to the methods below.
    pub(super) fn body_columns(
        &self,
        columns: &PartColumns,
        budget: &mut Budget,
    ) -> Result<Vec<Motion>, Error> {
        let count = self.blocks.iter().map(|b| b.size).sum();
        let mut out = budget.array::<Motion>(count)?;
        let mut start = 0;
        for block in &self.blocks {
            let n = block.size;
            let part = &mut out[start..start + n];
            for i in 0..n {
                let r = block.indices[i];
                let z = &self.rows[r].basis[i - self.rows[r].local];
                let mut h = [0.; 6];
                for (z, g) in z.iter().zip(columns.part(r)) {
                    for (h, g) in h.iter_mut().zip(g) {
                        *h += z * g;
                    }
                }
                for (j, known) in part[..i].iter().enumerate() {
                    for (h, k) in h.iter_mut().zip(known) {
                        *h -= block.lower[i * n + j] * k;
                    }
                }
                for h in &mut h {
                    *h = divide(*h, block.lower[i * n + i])?;
                }
                part[i] = h;
            }
            start += n;
        }
        Ok(out)
    }

    pub(super) fn coupled_cells(&self) -> usize {
        self.blocks.iter().map(|b| 2 * b.pairs.len()).sum()
    }

    /// Visit −E h by cell, the part of the body columns moved to the
    /// Cartesian graph by eliminating the jumps.
    pub(super) fn couple(
        &self,
        local: &[Motion],
        mut visit: impl FnMut(usize, Motion),
    ) -> Result<(), Error> {
        let mut start = 0;
        for block in &self.blocks {
            let part = &local[start..start + block.size];
            for (edge, &[a, b]) in block.pairs.iter().enumerate() {
                let mut g = [0.; 6];
                for (j, h) in part.iter().enumerate() {
                    let w = block.columns[j * block.width + edge];
                    for (g, h) in g.iter_mut().zip(h) {
                        *g = checked(*g + w * h)?;
                    }
                }
                visit(a, g.map(|v| -v));
                visit(b, g);
            }
            start += block.size;
        }
        Ok(())
    }

    pub(super) fn sources(&self) -> impl Iterator<Item = f64> + Clone + '_ {
        self.blocks.iter().flat_map(|b| b.source.iter().copied())
    }

    /// Account for a change of body velocity over `dt` in the jumps.
    pub(super) fn shift(
        &mut self,
        local: &[Motion],
        change: &Motion,
        dt: f64,
    ) -> Result<(), Error> {
        let sources = self.blocks.iter_mut().flat_map(|b| &mut b.source);
        for (s, h) in sources.zip(local) {
            let rate = h.iter().zip(change).map(|(h, v)| h * v).sum::<f64>();
            *s = checked(*s + divide(rate, dt)?)?;
        }
        Ok(())
    }

    pub(super) fn recover(&self, p: &[f64], out: &mut [Parts]) -> Result<(), Error> {
        // During back substitution the first slots of each output row
        // hold jump coordinates. Unoccupied parts can be anywhere.
        for block in &self.blocks {
            let n = block.size;
            for i in (0..n).rev() {
                let remaining = sum((i + 1..n).map(|j| {
                    let r = block.indices[j];
                    block.lower[j * n + i] * out[r][j - self.rows[r].local]
                }))?;
                let rhs = block.source[i] - block.transpose(i, p)? - remaining;
                let r = block.indices[i];
                out[r][i - self.rows[r].local] = divide(rhs, block.lower[i * n + i])?;
            }
        }
        for (row, values) in self.rows.iter().zip(out) {
            let jumps = *values;
            for (part, x) in values.iter_mut().enumerate() {
                *x = if row.volume[part] > 0. {
                    let delta = sum_checked(
                        row.basis[..row.jumps]
                            .iter()
                            .zip(jumps)
                            .map(|(z, jump)| multiply(z[part], jump)),
                    )?;
                    checked(p[row.cell] + delta)?
                } else {
                    0.
                };
            }
        }
        Ok(())
    }
}

impl PressureElimination for Elimination<'_> {
    fn subtract(&self, pressure: &[f64], out: &mut [f64]) -> Result<(), OperatorError> {
        for block in &self.blocks {
            for j in 0..block.size {
                let value = block
                    .transpose(j, pressure)
                    .map_err(|_| OperatorError::ArithmeticFailure)?;
                block
                    .subtract(j, value, out)
                    .map_err(|_| OperatorError::ArithmeticFailure)?;
            }
        }
        Ok(())
    }

    #[cfg(any(
        test,
        all(feature = "cuda", target_os = "linux", target_arch = "x86_64")
    ))]
    fn columns(&self, out: &mut LowRank) -> Result<(), OperatorError> {
        for block in &self.blocks {
            for j in 0..block.size {
                let column = block.pairs.iter().copied();
                out.push(-1., column.zip(block.column(j).iter().copied()))?;
            }
        }
        Ok(())
    }

    fn scaled_residual(&self, residual: &[f64], dt: f64) -> f64 {
        // Zᵀr = 0 after eliminating the jumps. The physical residuals
        // must be proportional to the degrees and sum to the MAC residual.
        let mut peak = 0f64;
        for row in self.rows {
            let q = residual[row.cell].abs() * dt;
            for (share, volume) in row.share.into_iter().zip(row.volume) {
                if volume > 0. {
                    peak = peak.max(q * share / volume);
                }
            }
        }
        peak
    }
}
