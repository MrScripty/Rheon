//! Alternative tangential exchanges on a single periodic slab.
//! Both directions along the interface have a common origin on the two levels.
use super::{Axis, Error, Face, InterfaceAdvection, Pair, Side, Update, checked, momentum_product};

// Each endpoint carries the value at the coarse centre plus a fixed
// transverse slope evaluated at +/- one quarter of a coarse span.
struct Endpoint {
    point: Face,
    lo: Face,
    hi: Face,
    slope: f64,
}

impl Pair<'_, '_, '_> {
    fn endpoints(&self, normal: Axis, outer: Face, inner: Face) -> (Endpoint, Option<Endpoint>) {
        let Face(axis, r) = inner;
        let a = axis.index();
        let c = 3 - a - normal.index();
        let n = self.coarse.state.grid.counts();
        let periodic = self.coarse.state.periodic;
        let mut p = outer.1;
        p[a] = r[a] / 2;
        p[c] = r[c] / 2;
        let sample = |point: [usize; 3]| {
            let mut lo = point;
            let mut hi = point;
            lo[c] = periodic.previous(c, point[c], n[c]);
            hi[c] = periodic.next(c, point[c], n[c]);
            Endpoint {
                point: Face(axis, point),
                lo: Face(axis, lo),
                hi: Face(axis, hi),
                slope: if r[c].is_multiple_of(2) {
                    -0.125
                } else {
                    0.125
                },
            }
        };
        let left = sample(p);
        let right = (r[a] % 2 == 1).then(|| {
            p[a] = periodic.next(a, p[a], n[a]);
            sample(p)
        });
        (left, right)
    }

    pub(super) fn affine_speed(
        &self,
        normal: Axis,
        outer: Face,
        inner: Face,
    ) -> Result<f64, Error> {
        let sample = |e: Endpoint| {
            self.coarse.speed(e.point)
                + e.slope * (self.coarse.speed(e.hi) - self.coarse.speed(e.lo))
        };
        let (left, right) = self.endpoints(normal, outer, inner);
        let coarse = if let Some(right) = right {
            0.5 * sample(left) + 0.5 * sample(right)
        } else {
            sample(left)
        };
        let fine = self.fine.speed(inner);
        // Distances to the interface are H/2 and H/4 respectively.
        checked(fine + (coarse - fine) / 3.)
    }

    // For p = e_outer - e_inner add m (p q^T - q p^T) u to the
    // momentum rate. Both p and q sum to zero. The dot product with
    // the stage velocities is zero, even when the mass flux changes
    // sign within a tile. All reads use the immutable stage source.
    pub(super) fn skew_speed(
        &mut self,
        side: Side,
        outer: Face,
        inner: Face,
        rate: f64,
    ) -> Result<f64, Error> {
        let Side(normal, high) = side;
        let d = normal.index();
        let u = self.coarse.speed(outer);
        let v = self.fine.speed(inner);
        let scale = momentum_product(self.stage_dt, momentum_product(rate, checked(v - u)?)?)?;
        let mut reconstruction = 0.;
        let mut net = 0.;
        let mut apply = |level: &mut Update<'_>, point: Face, weight: f64| -> Result<(), Error> {
            let push = momentum_product(scale, weight)?;
            reconstruction = checked(reconstruction + weight * (level.speed(point) - u))?;
            net = checked(net + push)?;
            level.correct(point, push, level.mass(point)?)
        };
        // The two nearest exterior cells can straddle the periodic seam.
        let mut neighbour = outer;
        let periodic = self.coarse.state.periodic;
        let size = self.coarse.state.grid.counts()[d];
        neighbour.1[d] = if high {
            periodic.next(d, outer.1[d], size)
        } else {
            periodic.previous(d, outer.1[d], size)
        };
        let transverse = if self.trace == InterfaceAdvection::Cycle {
            // Three-cell exchange on (neighbour, outer, inner). A normal
            // difference across two fine widths shifts the midpoint by
            // one quarter width. It supplies no transverse displacement.
            apply(&mut self.coarse, neighbour, -0.125)?;
            0.5
        } else {
            // Normal positions in fine widths are -1,-3,1/2,3/2,5/2,7/2,
            // weighted by 2,2,1,1,1,1. The weighted second moment is 41.
            // The midpoint supplies half the transverse slope and the
            // normal fit supplies a further 8/164.
            apply(&mut self.coarse, neighbour, -6. / 164.)?;
            for i in 0..4 {
                let mut point = inner;
                point.1[d] = if high { inner.1[d] - i } else { inner.1[d] + i };
                apply(&mut self.fine, point, (0.5 + i as f64) / 164.)?;
            }
            74. / 164.
        };
        let (left, right) = self.endpoints(normal, outer, inner);
        let weight = if right.is_some() {
            0.5 * transverse
        } else {
            transverse
        };
        for e in [Some(left), right].into_iter().flatten() {
            apply(&mut self.coarse, e.point, weight)?;
            apply(&mut self.coarse, e.hi, weight * e.slope)?;
            apply(&mut self.coarse, e.lo, -weight * e.slope)?;
        }
        // The outer coefficient closes the row. The shared flux below
        // supplies the p q^T term on the original two dual volumes.
        self.coarse.correct(outer, -net, self.coarse.mass(outer)?)?;
        checked(0.5 * u + 0.5 * v + reconstruction)
    }
}
