use super::{Bounds, Invalid, Moment, Patch, Point, Result, SweptAperture, aperture};
use crate::GridGeometry;
use crate::cut_cell::OVERHANG;
use std::array;

pub(super) struct Column {
    pub bounds: Bounds,
    pub d: usize,
    center: Point,
    width: Point,
}

impl Column {
    pub(super) fn new(
        grid: &GridGeometry,
        Patch {
            axis,
            p,
            at,
            lo,
            hi,
        }: Patch,
    ) -> Result<Self> {
        let d = axis.index();
        let shape = grid.face_counts(axis);
        if (0..3).any(|j| p[j] >= shape[j])
            || (p[d] == grid.counts()[d] && at != 0.)
            || lo
                .into_iter()
                .chain(hi)
                .chain([at])
                .any(|v| !(0.0..=1.).contains(&v))
        {
            return Err(Invalid::UnsupportedGrid.into());
        }
        let mut bounds = Bounds {
            lo: array::from_fn(|j| p[j] as f64 + lo[j]),
            hi: array::from_fn(|j| p[j] as f64 + hi[j]),
        };
        bounds.lo[d] = p[d] as f64 + at;
        // Far enough to contain a solid that crosses the high end.
        bounds.hi[d] = (grid.counts()[d] + 2 * OVERHANG) as f64;
        let mut center = array::from_fn(|j| 0.5 * (bounds.lo[j] + bounds.hi[j]));
        center[d] = bounds.lo[d];
        let width: Point = array::from_fn(|j| bounds.hi[j] - bounds.lo[j]);
        if (0..3).any(|j| j != d && hi[j] > lo[j] && !width[j].is_normal()) {
            return Err(Invalid::InsufficientPrecision.into());
        }
        Ok(Self {
            bounds,
            d,
            center,
            width,
        })
    }

    pub(super) fn touches(&self, body: Bounds) -> bool {
        (0..3).all(|j| {
            let hi = if j == self.d {
                self.bounds.lo[j]
            } else {
                self.bounds.hi[j]
            };
            self.bounds.lo[j] <= body.hi[j] && hi >= body.lo[j]
        })
    }

    pub(super) fn intersects_grid(&self) -> bool {
        self.width.iter().all(|&x| x > 0.)
    }

    pub(super) fn opening(
        &self,
        grid: &GridGeometry,
        [a, x, y, t]: Moment,
    ) -> Result<SweptAperture> {
        let e = (self.d + 1) % 3;
        let f = (self.d + 2) % 3;
        let mut center = self.center;
        let mut time_fraction = 0.5;
        let mut area_m2 = 0.;
        if self.width[e] > 0. && self.width[f] > 0. {
            let area = self.width[e] * self.width[f];
            if !area.is_normal() {
                return Err(Invalid::InsufficientPrecision.into());
            }
            // Normalize to a unit rectangle so the closed/open checks
            // use the same relative tolerance as complete MAC faces.
            let [open, u, v, dt] = aperture([
                1. - a / area,
                -x / area / self.width[e],
                -y / area / self.width[f],
                -t / area,
            ])?;
            if open > 0. {
                let h = grid.spacing();
                area_m2 = (h[e] * h[f]) * (open * area);
                if !area_m2.is_normal() {
                    return Err(Invalid::InsufficientPrecision.into());
                }
                center[e] += self.width[e] * (u / open);
                center[f] += self.width[f] * (v / open);
                time_fraction += dt / open;
            }
        }
        let centroid_m = array::from_fn(|j| grid.origin()[j] + center[j] * grid.spacing()[j]);
        Ok(SweptAperture {
            area_m2,
            centroid_m,
            time_fraction,
        })
    }
}
