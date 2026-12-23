//! Host layout of a sparse correction. Long columns are cut into segments
//! that the device adds up in parallel. The result goes back to the cells by
//! rows, so that no two threads write to the same cell.
use super::{Correction, Error, Workspace, rheon_cuda_pcg_correct, status};

const SEGMENT: usize = 256;

#[derive(Default)]
struct Layout {
    cells: Vec<i32>,
    segments: Vec<i32>,
    columns: Vec<i32>,
    rows: Vec<i32>,
    row_starts: Vec<i32>,
    row_columns: Vec<i32>,
    row_weights: Vec<f64>,
}

fn int(value: usize) -> Result<i32, Error> {
    i32::try_from(value).map_err(|_| Error::InvalidInput)
}

impl Layout {
    fn new(input: Correction<'_>, count: usize) -> Result<Self, Error> {
        let Correction {
            ends,
            signs,
            cells,
            weights,
        } = input;
        if ends.len() != signs.len()
            || cells.len() != weights.len()
            || ends.last().copied().unwrap_or(0) != cells.len()
            || !ends.is_sorted()
            || signs.iter().chain(weights).any(|v| !v.is_finite())
        {
            return Err(Error::InvalidInput);
        }
        let mut out = Self::default();
        // Cell, column and coefficient of the transposed correction.
        let mut entries = Vec::with_capacity(2 * cells.len());
        out.cells.reserve_exact(2 * cells.len());
        let mut start = 0;
        for (column, &end) in ends.iter().enumerate() {
            let column = int(column)?;
            out.columns.push(int(out.segments.len())?);
            out.segments
                .extend((start..end).step_by(SEGMENT).map(|i| i as i32));
            for (&[a, b], &w) in cells[start..end].iter().zip(&weights[start..end]) {
                if a as usize >= count || (b != u32::MAX && b as usize >= count) {
                    return Err(Error::InvalidInput);
                }
                entries.push((a as i32, column, w));
                out.cells.push(a as i32);
                if b == u32::MAX {
                    out.cells.push(-1);
                } else {
                    entries.push((b as i32, column, -w));
                    out.cells.push(b as i32);
                }
            }
            start = end;
        }
        int(entries.len())?;
        out.columns.push(int(out.segments.len())?);
        out.segments.push(int(cells.len())?);
        // Columns stay in order within a row.
        entries.sort_by_key(|&(cell, ..)| cell);
        for (i, &(cell, column, w)) in entries.iter().enumerate() {
            if out.rows.last() != Some(&cell) {
                out.rows.push(cell);
                out.row_starts.push(int(i)?);
            }
            out.row_columns.push(column);
            out.row_weights.push(w);
        }
        out.row_starts.push(int(entries.len())?);
        Ok(out)
    }
}

impl Workspace {
    /// Replace the correction of the next solve.
    pub(super) fn correct(&mut self, input: Option<Correction<'_>>) -> Result<(), Error> {
        let input = input.filter(|c| !c.cells.is_empty());
        let Some(input) = input else {
            // SAFETY: Zero columns are the only values read in this case.
            return status("clear pressure correction", unsafe {
                rheon_cuda_pcg_correct(
                    self.native.as_ptr(),
                    [0; 5].as_ptr(),
                    std::ptr::null(),
                    std::ptr::null(),
                )
            });
        };
        let layout = Layout::new(input, self.count)?;
        let counts = [
            int(input.signs.len())?,
            int(layout.segments.len() - 1)?,
            int(input.weights.len())?,
            int(layout.rows.len())?,
            int(layout.row_weights.len())?,
        ];
        let integers = [
            &layout.cells,
            &layout.segments,
            &layout.columns,
            &layout.rows,
            &layout.row_starts,
            &layout.row_columns,
        ]
        .map(|v| v.as_ptr());
        let reals = [input.weights, input.signs, &layout.row_weights].map(<[f64]>::as_ptr);
        // SAFETY: The layout above matches the counts, and every cell index
        // was checked against the device vectors. Native completes the
        // uploads before returning, including on failure.
        status("upload pressure correction", unsafe {
            rheon_cuda_pcg_correct(
                self.native.as_ptr(),
                counts.as_ptr(),
                integers.as_ptr(),
                reals.as_ptr(),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Stencil;

    #[test]
    fn layout_rejects_cells_and_columns_out_of_range() {
        let base = Correction {
            ends: &[2],
            signs: &[-1.0],
            cells: &[[0, 1], [2, u32::MAX]],
            weights: &[0.5, 0.25],
        };
        let layout = Layout::new(base, 3).unwrap();
        assert_eq!(layout.rows, [0, 1, 2]);
        assert_eq!(layout.row_weights, [0.5, -0.5, 0.25]);
        assert!(Layout::new(base, 2).is_err());
        assert!(Layout::new(Correction { ends: &[1], ..base }, 3).is_err());
        assert!(Layout::new(Correction { signs: &[], ..base }, 3).is_err());
        let weights = &[f64::NAN, 0.0];
        assert!(Layout::new(Correction { weights, ..base }, 3).is_err());
    }

    #[test]
    #[ignore = "requires CUDA and a supported NVIDIA device"]
    fn cuda_solves_with_long_and_short_columns() {
        const N: usize = 16;
        let n = N * N * N;
        let mut diagonal = vec![0.0; n];
        let mut lower = [vec![0.0; n], vec![0.0; n], vec![0.0; n]];
        let stride = [1, N, N * N];
        for i in 0..n {
            for d in 0..3 {
                if !(i / stride[d]).is_multiple_of(N) {
                    lower[d][i] = 1.0;
                    diagonal[i] += 1.0;
                    diagonal[i - stride[d]] += 1.0;
                }
            }
        }
        // Remove part of two edges and add one dense, balanced column.
        let mut cells = vec![[100, 101], [101, 117]];
        let mut weights = vec![0.6, 0.3];
        for i in 0..1500_u32 {
            cells.push([i, u32::MAX]);
            weights.push(if i % 2 == 0 { 0.4 } else { -0.4 });
        }
        let ends = [1, 2, cells.len()];
        let signs = [-1.0, -1.0, 1.0];
        let correction = Correction {
            ends: &ends,
            signs: &signs,
            cells: &cells,
            weights: &weights,
        };
        let mut rhs = vec![0.0; n];
        (rhs[3], rhs[n - 9]) = (1.0, -1.0);
        let multiply = |x: &[f64]| {
            let mut y = vec![0.0; n];
            for i in 0..n {
                for d in 0..3 {
                    if lower[d][i] > 0.0 {
                        let q = x[i] - x[i - stride[d]];
                        y[i] += q;
                        y[i - stride[d]] -= q;
                    }
                }
            }
            let mut start = 0;
            for (&end, &sign) in ends.iter().zip(&signs) {
                let column = || cells[start..end].iter().zip(&weights[start..end]);
                let at = |i: u32| if i == u32::MAX { 0.0 } else { x[i as usize] };
                let t: f64 = column().map(|(&[a, b], w)| w * (at(a) - at(b))).sum();
                for (&[a, b], w) in column() {
                    y[a as usize] += sign * w * t;
                    if b != u32::MAX {
                        y[b as usize] -= sign * w * t;
                    }
                }
                start = end;
            }
            y
        };
        let mut workspace = Workspace::with_multigrid([N; 3]).unwrap();
        let fixed = vec![0.0; n];
        for corrected in [true, false, true] {
            let stencil = Stencil {
                diagonal: &diagonal,
                dirichlet: &fixed,
                lower: [&lower[0], &lower[1], &lower[2]],
            };
            let mut start = rhs.clone();
            start[7] = 0.0;
            let mut solve = workspace
                .begin_with_correction(stencil, corrected.then_some(correction), &start, Some(7))
                .unwrap();
            let mut steps = 1;
            while solve.advance().unwrap() > 1e-11 {
                solve.continue_with(None).unwrap();
                steps += 1;
                assert!(steps < 100);
            }
            let mut x = vec![0.0; n];
            solve.read(&mut x).unwrap();
            let error = multiply(&x)
                .iter()
                .zip(&rhs)
                .fold(0.0_f64, |e, (a, b)| e.max((a - b).abs()));
            // The host operator always contains the correction, so a solve
            // without it must fail this check.
            assert_eq!(error < 1e-9, corrected, "{error}");
        }
    }
}
