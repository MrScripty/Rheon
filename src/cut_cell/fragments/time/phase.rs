//! Clip the open polygons and the translated PLIC half-space at the
//! same instant. Between contact events every translating vertex is
//! affine, so the selected and open areas are at most quadratic.
mod contacts;

use super::{
    ApertureSweep, Axis, Error, FragmentGeometry, Point, ROUND, Result, Window, integrate::gauss,
};
use crate::cut_cell::{Sum, swept::AperturePlane};
use std::array;

#[derive(Clone, Copy)]
struct Front {
    n: Point,
    offset: f64,
    rate: f64,
}

impl Front {
    fn new(axis: Axis, plane: AperturePlane) -> Result<Self> {
        let (n, offset, rate) = plane.transverse(axis)?;
        Ok(Self { n, offset, rate })
    }

    fn sample(self, sweep: &ApertureSweep, window: Window, t: f64) -> Result<[f64; 2]> {
        let (column, bounds) = window.section(sweep, t)?;
        if (0..3).any(|d| bounds.hi[d] <= bounds.lo[d]) {
            return Ok([0.; 2]);
        }
        let [nx, ny, nz] = self.n;
        let k = self.offset + t * self.rate;
        let distance = |[x, z]: [f64; 2], y: f64| nx * x + ny * y + nz * z - k;
        let mut selected = 0.;
        let mut wet = 0.;
        let mut add = |distances: [f64; 3], area: f64| {
            wet += area;
            selected += area * AperturePlane::triangle_fraction(distances);
        };
        if window.axis == Axis::Y {
            let y = window.at;
            let mut polygon = |p: &super::super::Polygon| {
                p.triangles(|points, area| add(points.map(|xz| distance(xz, y)), area))
            };
            if y < column.y[0] || y > column.y[1] {
                polygon(&bounds.section())?;
            } else {
                for piece in &column.sections(bounds)?.0 {
                    polygon(piece)?;
                }
            }
        } else {
            column.strips(bounds, window.axis, window.at, |a, b, lo, hi| {
                let area = 0.5 * (b[0] - a[0]).hypot(b[1] - a[1]) * (hi - lo);
                if area > 0. {
                    let left = distance(a, lo);
                    let right = distance(b, hi);
                    add([left, distance(a, hi), right], area);
                    add([left, distance(b, lo), right], area);
                }
            });
        }
        if !selected.is_finite() || !wet.is_finite() || wet > 1. + 16. * ROUND {
            return Err(Error::InsufficientPrecision);
        }
        Ok([selected.min(wet), wet])
    }
}

impl ApertureSweep {
    /// A prism has one divider per split cell. Its internal link spans
    /// the full donor side. Only Cartesian outlets can be subdivided.
    pub(crate) fn phase(
        &self,
        old: &FragmentGeometry,
        next: &FragmentGeometry,
        index: usize,
        plane: AperturePlane,
    ) -> Result<[f64; 2]> {
        let window = self.window(old, next, index)?;
        self.phase_window(window, plane)
    }

    fn phase_window(&self, window: Window, plane: AperturePlane) -> Result<[f64; 2]> {
        let d = window.axis.index();
        let h = self.grid().spacing();
        let scale = h[(d + 1) % 3] * h[(d + 2) % 3];
        let front = Front::new(window.axis, plane)?;
        let mut events = self.events(window)?;
        front.contacts(self, window, &mut events)?;
        let mut sums = [Sum::default(); 2];
        let mut work = 1024;
        let sample = |s| front.sample(self, window, s);
        for pair in events.times().windows(2) {
            if pair[0] == pair[1] {
                continue;
            }
            let values = gauss(
                &sample,
                self.angle_rad == 0.,
                [pair[0], pair[1]],
                &mut work,
                16,
            )?;
            for (sum, x) in sums.iter_mut().zip(values) {
                sum.add(x);
            }
        }
        let result: [f64; 2] = array::from_fn(|i| sums[i].value() * scale);
        if result.into_iter().any(|x| !x.is_finite() || x < 0.)
            || result[0] > result[1] + 16. * ROUND * scale
        {
            return Err(Error::InsufficientPrecision);
        }
        Ok([result[0].min(result[1]), result[1]])
    }
}

#[cfg(test)]
mod tests;
