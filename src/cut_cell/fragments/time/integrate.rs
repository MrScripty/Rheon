//! Gaussian integration of projected area and first moments in space and
//! time. The work bound and all scratch space are independent of grid size.
use super::{ApertureSweep, Bounds, Error, Footprint, Result, SweptAperture, Window};
use crate::cut_cell::fragments::prism::Column;
use crate::cut_cell::{ROUND, coordinate};
use std::array;

// Area, then first moments in local X,Y,Z and normalized time.
type Moments = [f64; 5];

impl Window {
    pub(super) fn world_lattice(self) -> Bounds {
        let d = self.axis.index();
        let mut b = self.bounds;
        b.lo[d] = self.at;
        b.hi[d] = self.at;
        b.lo = array::from_fn(|j| b.lo[j] + self.p[j] as f64);
        b.hi = array::from_fn(|j| b.hi[j] + self.p[j] as f64);
        b
    }

    pub(super) fn section(self, sweep: &ApertureSweep, s: f64) -> Result<(Column, Bounds)> {
        let rect = sweep.rectangle(s);
        let mut bounds = self.bounds;
        for rule in self.embedded.into_iter().flatten() {
            // Moving dividers are only legal within a solid strip. Recover
            // the strip at the quadrature node instead of interpolating its
            // endpoint positions through a potentially open corner.
            let cell = rule.cell;
            let p = coordinate(sweep.grid().counts(), cell);
            let split = rect
                .local(p)?
                .split(Bounds::CELL, cell)?
                .filter(|r| r.axis == rule.axis)
                .ok_or(Error::UnresolvedCell { cell })?;
            let offset = 0.5 * (split.gap[0] + split.gap[1]);
            bounds.restrict(rule.axis, offset, rule.part);
        }
        Ok((rect.local(self.p)?, bounds))
    }

    fn sample(self, sweep: &ApertureSweep, s: f64) -> Result<Moments> {
        let (column, bounds) = self.section(sweep, s)?;
        let a = column.aperture(bounds, self.axis, self.at)?;
        let mut c = a.center();
        c[self.axis.index()] = self.at;
        Ok([
            a.value,
            c[0] * a.value,
            c[1] * a.value,
            c[2] * a.value,
            s * a.value,
        ])
    }
}

pub(super) fn gauss<const N: usize>(
    sample: &impl Fn(f64) -> Result<[f64; N]>,
    translating: bool,
    [l, r]: [f64; 2],
    left: &mut usize,
    depth: u8,
) -> Result<[f64; N]> {
    *left = left.checked_sub(1).ok_or(Error::RasterizationLimit)?;
    let center = 0.5 * (l + r);
    let half = 0.5 * (r - l);
    let pair = |t: f64| -> Result<[f64; N]> {
        let a = sample(center - half * t)?;
        let b = sample(center + half * t)?;
        Ok(array::from_fn(|i| a[i] + b[i]))
    };
    // After splitting at contact events, all translating vertices
    // and intervals are affine. Two nodes integrate the cubic moments.
    if translating {
        return Ok(pair(1. / 3_f64.sqrt())?.map(|x| half * x));
    }
    let mid = sample(center)?;
    let outer = pair(0.774_596_669_241_483_4)?;
    let three: [f64; N] = array::from_fn(|i| (8. * mid[i] + 5. * outer[i]) * (half / 9.));
    let a = pair(0.538_469_310_105_683_1)?;
    let b = pair(0.906_179_845_938_664)?;
    let five: [f64; N] = array::from_fn(|i| {
        half * (0.568_888_888_888_888_9 * mid[i]
            + 0.478_628_670_499_366_47 * a[i]
            + 0.236_926_885_056_189_08 * b[i])
    });
    if three
        .into_iter()
        .zip(five)
        .all(|(u, v)| (u - v).abs() <= ROUND * (r - l) + 16. * f64::EPSILON)
    {
        return Ok(five);
    }
    if depth == 0 {
        return Err(Error::InsufficientPrecision);
    }
    let first = gauss(sample, translating, [l, center], left, depth - 1)?;
    let second = gauss(sample, translating, [center, r], left, depth - 1)?;
    Ok(array::from_fn(|i| first[i] + second[i]))
}

impl ApertureSweep {
    pub(super) fn integrate(&self, face: Window) -> Result<SweptAperture> {
        let d = face.axis.index();
        let bounds = face.world_lattice();
        let h = self.grid().spacing();
        let origin = self.grid().origin();
        let full_area = h[(d + 1) % 3] * h[(d + 2) % 3];
        let midpoint = array::from_fn(|i| origin[i] + 0.5 * (bounds.lo[i] + bounds.hi[i]) * h[i]);
        let uniform = |a: f64| SweptAperture {
            area_m2: a * full_area,
            centroid_m: midpoint,
            time_fraction: 0.5,
        };
        if (0..3).any(|i| face.bounds.hi[i] <= face.bounds.lo[i]) {
            return Ok(uniform(0.));
        }
        let footprint = if face.embedded.iter().all(Option::is_none) {
            self.footprint(bounds)
        } else {
            Footprint::Uncertain
        };
        match footprint {
            Footprint::Outside => {
                return Ok(uniform(
                    (0..3)
                        .filter(|&i| i != d)
                        .map(|i| face.bounds.hi[i] - face.bounds.lo[i])
                        .product(),
                ));
            }
            Footprint::Inside
                if bounds.lo[1] > self.start.y[0].max(self.finish.y[0]) + 16. * ROUND
                    && bounds.hi[1] < self.start.y[1].min(self.finish.y[1]) - 16. * ROUND =>
            {
                return Ok(uniform(0.));
            }
            _ => {}
        }
        let mut total = [0.; 5];
        if self.angle_rad == 0. && self.displacement_m == [0.; 3]
            || matches!(footprint, Footprint::Inside) && self.displacement_m[1] == 0.
        {
            total = face.sample(self, 0.5)?;
        } else {
            let events = self.events(face)?;
            let mut work = 512;
            for interval in events.times().windows(2) {
                if interval[0] == interval[1] {
                    continue;
                }
                let piece = gauss(
                    &|s| face.sample(self, s),
                    self.angle_rad == 0.,
                    [interval[0], interval[1]],
                    &mut work,
                    12,
                )?;
                for (sum, value) in total.iter_mut().zip(piece) {
                    *sum += value;
                }
            }
        }
        let area = total[0];
        if area == 0. {
            return Ok(uniform(0.));
        }
        if !area.is_normal()
            || !(0. ..=1. + ROUND).contains(&area)
            || total.iter().any(|x| !x.is_finite())
        {
            return Err(Error::InsufficientPrecision);
        }
        let centroid_m =
            array::from_fn(|i| origin[i] + (face.p[i] as f64 + total[1 + i] / area) * h[i]);
        let time_fraction = total[4] / area;
        let area_m2 = full_area * area.min(1.);
        if !area_m2.is_normal() || !(0.0..=1.).contains(&time_fraction) {
            return Err(Error::InsufficientPrecision);
        }
        Ok(SweptAperture {
            area_m2,
            centroid_m,
            time_fraction,
        })
    }
}
