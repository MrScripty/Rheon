//! Three-cell exchange for tangential velocities along a periodic slab normal.
//! With widths w in fine units and centre distances d, the coefficient at
//! i is (w_i² - 1) / (8 d_left d_right). It vanishes in the fine interior.
//! A coarse centre next to the slab has weight 1/8, applied per shared
//! half tile in trace.rs. The remaining coarse centres have weight 3/32.
use super::{Axis, Error, Face, Pair, Side, checked, momentum_product};

impl Pair<'_, '_, '_> {
    pub(super) fn coarse_cycles(&mut self, cancel: &mut impl FnMut() -> bool) -> Result<(), Error> {
        let partial = self.fine.state.refinement_axes();
        let normal = Axis::ALL
            .into_iter()
            .find(|a| partial[a.index()])
            .ok_or(Error::UnsupportedPeriodicFlow)?;
        let d = normal.index();
        let n = self.coarse.state.grid.counts();
        let low = self.block.lower()[d];
        let high = self.block.upper()[d];
        // Skip the two layers touching the slab. Each exterior side has
        // at least one cell, so the periodic join is always in the exterior.
        let mut count = 0usize;
        for tangent in Axis::ALL {
            if tangent == normal {
                continue;
            }
            let a = tangent.index();
            let b = 3 - d - a;
            for k in 0..n[b] {
                for j in 0..n[a] {
                    for i in (0..low - 1).chain(high + 1..n[d]) {
                        if count.is_multiple_of(256) && cancel() {
                            return Err(Error::Cancelled);
                        }
                        count += 1;
                        let mut p = [0; 3];
                        p[d] = i;
                        p[a] = j;
                        p[b] = k;
                        self.coarse_triple(normal, Face(tangent, p))?;
                    }
                }
            }
        }
        Ok(())
    }

    fn coarse_triple(&mut self, normal: Axis, centre: Face) -> Result<(), Error> {
        let grid = &mut self.coarse;
        // A single signed mass rate weights the entire skew block, even
        // if the two surrounding rates differ. Both point along +normal.
        let rate = checked(
            0.5 * grid.dual(centre, Side(normal, false))?
                + 0.5 * grid.dual(centre, Side(normal, true))?,
        )?;
        if rate == 0. {
            return Ok(());
        }
        let d = normal.index();
        let n = grid.state.grid.counts()[d];
        let periodic = grid.state.periodic;
        let mut left = centre;
        let mut right = centre;
        left.1[d] = periodic.previous(d, centre.1[d], n);
        right.1[d] = periodic.next(d, centre.1[d], n);

        // All three velocities belong to the immutable stage source.
        // Impulses proportional to (r-c, l-r, c-l) sum to zero and
        // have zero dot product with (l,c,r).
        let scale = momentum_product(self.stage_dt, rate)? * (3. / 32.);
        let u = grid.speed(centre);
        let lo = momentum_product(scale, checked(grid.speed(right) - u)?)?;
        let hi = momentum_product(scale, checked(u - grid.speed(left))?)?;
        grid.correct(left, lo, grid.mass(left)?)?;
        grid.correct(centre, checked(-lo - hi)?, grid.mass(centre)?)?;
        grid.correct(right, hi, grid.mass(right)?)
    }
}
