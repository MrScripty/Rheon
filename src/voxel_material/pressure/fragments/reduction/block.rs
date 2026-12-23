use super::{Block, Budget, Error, MAX_PARTS, Panel, Row, checked, divide, multiply, sum};

impl Block {
    pub(super) fn allocate(&mut self, budget: &mut Budget) -> Result<(), Error> {
        let n = self.size;
        self.indices = budget.array(n)?;
        self.source = budget.array(n)?;
        self.lower = budget.array(n.checked_mul(n).ok_or(Error::CapacityOverflow)?)?;
        self.columns = budget.array(n.checked_mul(self.width).ok_or(Error::CapacityOverflow)?)?;
        self.pairs = budget.array(self.width)?;
        // Reuse width as the insertion cursor until assembly is complete.
        self.width = 0;
        Ok(())
    }

    pub(super) fn assemble(&mut self, rows: &[Row], panel: &Panel) -> Result<(), Error> {
        // The panel contributes w * (Z_low - Z_high)(Z_low - Z_high)ᵀ.
        // An internal edge uses the same set of local coordinates on
        // both sides, so subtract those coefficients before the product.
        let mut terms = [(0usize, 0f64); 2 * (MAX_PARTS - 1)];
        let mut len = 0;
        for (side, port) in panel.ports.iter().enumerate() {
            let Some(i) = port.index else { continue };
            let row = &rows[i];
            for (k, z) in row.basis[..row.jumps].iter().enumerate() {
                let value = z[port.part];
                if side == 1 && port.index == panel.ports[0].index {
                    terms[k].1 -= value;
                } else {
                    terms[len] = (row.local + k, if side == 0 { value } else { -value });
                    len += 1;
                }
            }
        }
        let terms = &terms[..len];
        for &(i, u) in terms {
            let coefficient = multiply(panel.weight, u)?;
            for &(j, v) in terms {
                let entry = &mut self.lower[i * self.size + j];
                *entry = checked(*entry + multiply(coefficient, v)?)?;
            }
            if panel.cartesian.is_some() {
                self.columns[i * self.pairs.len() + self.width] = coefficient;
            }
        }
        // Internal partition links contribute to D only. They never create
        // an edge to an unrelated Cartesian cell.
        if panel.cartesian.is_some() {
            self.pairs[self.width] = panel.ports.map(|p| p.cell);
            self.width += 1;
        }
        Ok(())
    }

    pub(super) fn factor(&mut self, cancel: &mut impl FnMut() -> bool) -> Result<(), Error> {
        let n = self.size;
        let m = self.width;
        for i in 0..n {
            if cancel() {
                return Err(Error::Cancelled);
            }
            for j in 0..=i {
                let product = sum((0..j).map(|k| self.lower[i * n + k] * self.lower[j * n + k]))?;
                let v = checked(self.lower[i * n + j] - product)?;
                self.lower[i * n + j] = if i == j {
                    if v <= 0. {
                        return Err(Error::DisconnectedFluid);
                    }
                    checked(v.sqrt())?
                } else {
                    divide(v, self.lower[j * n + j])?
                };
            }
            // Solve H [Eᵀ y] = [Bᵀ Zᵀb] by forward substitution. No
            // inverse or extra full-grid vectors are materialized.
            let pivot = self.lower[i * n + i];
            let shift = sum((0..i).map(|j| self.lower[i * n + j] * self.source[j]))?;
            self.source[i] = divide(self.source[i] - shift, pivot)?;
            for edge in 0..m {
                if edge % 1024 == 0 && cancel() {
                    return Err(Error::Cancelled);
                }
                let shift =
                    sum((0..i).map(|j| self.lower[i * n + j] * self.columns[j * m + edge]))?;
                self.columns[i * m + edge] = divide(self.columns[i * m + edge] - shift, pivot)?;
            }
        }
        Ok(())
    }

    pub(super) fn column(&self, j: usize) -> &[f64] {
        &self.columns[j * self.width..(j + 1) * self.width]
    }

    pub(super) fn transpose(&self, j: usize, x: &[f64]) -> Result<f64, Error> {
        sum(self
            .pairs
            .iter()
            .zip(self.column(j))
            .map(|(&[a, b], &w)| w * (x[a] - x[b])))
    }

    pub(super) fn subtract(&self, j: usize, value: f64, out: &mut [f64]) -> Result<(), Error> {
        for (&[a, b], &w) in self.pairs.iter().zip(self.column(j)) {
            let q = multiply(w, value)?;
            out[a] = checked(out[a] - q)?;
            out[b] = checked(out[b] + q)?;
        }
        Ok(())
    }
}
