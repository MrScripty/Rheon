//! Mean-flow energy transfer on the actual staggered strain rows.
use super::{Axis, Channel, Error, Result, State, Total, checked, coordinate, divide, multiply};

impl Channel {
    // Reconstruct the molecular contribution on the velocity predictor,
    // before viscosity. The stationary wall terms are purely molecular
    // and are assembled separately. In matched mode distribute each
    // interior row's turbulent loss to the cells supporting that strain.
    pub(super) fn sample_strain(
        &mut self,
        state: &State,
        dt: f64,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<f64> {
        let grid = state.geometry();
        let n = grid.counts();
        let h = grid.spacing();
        let speed = |d: usize, p| {
            let axis = Axis::ALL[d];
            state.velocity[d][grid.face_unchecked(axis, p)]
        };
        let mut sum = Total::default();
        for i in 0..grid.cell_len() {
            if i % 4096 == 0 && cancelled() {
                return Err(Error::Cancelled);
            }
            if state.solid_index(i) {
                continue;
            }
            let p = coordinate(grid, i);
            // Low neighbor of each cell, including the periodic seam.
            // A missing neighbor excludes the entire mixed edge.
            let previous: [Option<usize>; 3] = std::array::from_fn(|d| {
                p[d].checked_sub(1)
                    .or_else(|| state.periodic.0[d].then_some(n[d] - 1))
            });
            for d in 0..3 {
                let mut q = p;
                q[d] += 1;
                let diagonal = 2. * ((speed(d, q) - speed(d, p)) / h[d]).powi(2);
                sum.add(diagonal);
                if self.matched {
                    self.next[0][i] += diagonal;
                }
                let Some(lo) = previous[d] else { continue };
                q[d] = lo;
                for (b, &other) in previous[..d].iter().enumerate() {
                    let Some(lo_b) = other else { continue };
                    let mut r = p;
                    r[b] = lo_b;
                    let mut opposite = q;
                    opposite[b] = lo_b;
                    if state.solid().is_some()
                        && [q, r, opposite].into_iter().any(|c| state.solid_cell(c))
                    {
                        continue;
                    }
                    let mixed = ((speed(d, p) - speed(d, r)) / h[b]
                        + (speed(b, p) - speed(b, q)) / h[d])
                        .powi(2);
                    sum.add(mixed);
                    if self.matched {
                        let cells = [
                            i,
                            grid.cell_unchecked(q),
                            grid.cell_unchecked(r),
                            grid.cell_unchecked(opposite),
                        ];
                        self.scatter(cells, mixed)?;
                    }
                }
            }
        }
        if self.end_shear {
            super::super::channel_end::edges(state, |edge| {
                let half = checked(0.5 * edge.slope.powi(2))?;
                sum.add(half);
                if self.matched {
                    let [a, b] = edge.cells;
                    self.scatter([a, b, a, b], half)?;
                }
                Ok(())
            })?;
        }
        checked(dt * self.nu * (sum.result()? / self.fluid_cells as f64))
    }

    // For the harmonic mean H of four total viscosities μᵢ,
    // H − μ = Σ (μᵢ − μ) (H / 4μᵢ). Store just the multiplier of νt.
    // The same multiplier gives ω production as νt tends to zero.
    fn scatter(&mut self, cells: [usize; 4], mixed: f64) -> Result<()> {
        let mu = cells.map(|j| self.cells[j].mu);
        let minimum = mu.into_iter().fold(f64::INFINITY, f64::min);
        let weights = mu.map(|v| minimum / v);
        let sum = weights.iter().sum::<f64>();
        for (j, weight) in cells.into_iter().zip(weights) {
            self.next[0][j] += checked(mixed * (weight / sum))?;
        }
        Ok(())
    }

    // Compare with the bulk power actually assembled on the chosen backend,
    // including rows that exchange work through prescribed velocities.
    pub(in crate::voxel_material::viscosity) fn record_bulk_work(
        &mut self,
        state: &State,
        bulk_power: f64,
    ) -> Result<()> {
        let r = &mut self.pending.as_mut().ok_or(Error::InvalidSettings)?.0;
        let grid = state.geometry();
        let mass = multiply(grid.cell_volume() * self.fluid_cells as f64, self.rho)?;
        r.bulk_work = multiply(self.dt, divide(bulk_power, mass)?)?;
        Ok(())
    }
}
