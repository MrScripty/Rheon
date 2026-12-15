//! A prescribed transition may be inside a parent dual volume. Keep the
//! rest of that parent as one volume by default. An optional geometric
//! transition splits coarse remainders but never the outer neighbour.
use super::{Error, first_count};

#[derive(Clone, Copy)]
pub(super) struct Partition {
    pub(super) depth: f64,
    fine: f64,
    count: usize,
    coarse: usize,
}

impl Partition {
    pub(super) fn len(self) -> usize {
        self.count + self.coarse
    }

    // Change only the interval below the requested physical depth.
    pub(super) fn ensure_minimum(&mut self, minimum: usize) -> Result<(), Error> {
        self.count = self.count.max(minimum);
        if !(0.5 * self.layer(0).0).is_normal() {
            return Err(Error::ArithmeticFailure);
        }
        Ok(())
    }

    // Return the layer width and the location of its left interface in
    // parent coordinates. Interpolation is linear in distance, not index.
    pub(super) fn layer(self, i: usize) -> (f64, f64) {
        if i < self.count {
            let r = i as f64 / self.count as f64;
            (self.fine / self.count as f64, r * (self.fine / self.depth))
        } else if self.coarse == 1 {
            (self.depth - self.fine, self.fine / self.depth)
        } else {
            // Lengths are b, 2b, 4b, ... . Their exact partial sums
            // determine the interpolation point for transverse strain.
            let b = (self.depth - self.fine) / ((1 << self.coarse) - 1) as f64;
            let scale = (1 << (i - self.count)) as f64;
            (b * scale, (self.fine + b * (scale - 1.)) / self.depth)
        }
    }
}

// Extend the fine band with a smooth change of scale. At distance x
// past the band, target a local spacing of 2*dx + x. Doubling within a
// parent spans length (2^m - 1)*(2*dx + x) in m layers. Round m to
// the nearest integer, then fit the widths to that parent's boundaries.
// The last parent participates in the implicit solve as a single mean.
pub(super) fn taper(parents: &mut [Partition; 4], split: usize) -> Result<(), Error> {
    let mut scale = 2. * (parents[3].depth / split as f64);
    if !scale.is_normal() {
        return Err(Error::ArithmeticFailure);
    }
    for part in &mut parents[..3] {
        if part.coarse == 0 {
            continue;
        }
        let length = part.depth - part.fine;
        let span = 1. + length / scale;
        // At most 32 subdivisions per nominal parent. A coarse
        // remainder is at most one full wet parent, so span <= 17.
        if !span.is_finite() || span > 18. {
            return Err(Error::ArithmeticFailure);
        }
        let mut threshold = 2. * std::f64::consts::SQRT_2;
        while span >= threshold {
            part.coarse += 1;
            threshold *= 2.;
        }
        if !(0.5 * part.layer(part.count).0).is_normal() {
            return Err(Error::ArithmeticFailure);
        }
        scale += length;
    }
    Ok(())
}

pub(super) fn partition<const N: usize>(
    mass: [f64; N],
    area_density: f64,
    wet: f64,
    split: usize,
    depth_m: Option<f64>,
) -> Result<[Partition; N], Error> {
    let depths = mass.map(|m| m / area_density);
    if depths.iter().any(|d| !d.is_normal() || *d <= 0.) {
        return Err(Error::ArithmeticFailure);
    }
    // Only snap a transition to an existing interface within roundoff.
    // This prevents a coincident grid plane creating a spurious layer.
    let tolerance = 128. * f64::EPSILON * depths[N - 1];
    let mut start = 0.;
    let parents = std::array::from_fn(|j| {
        let depth = depths[j];
        let left = start;
        start += depth;
        let target = depth_m.unwrap_or(start);
        let (fine, count) = if j == N - 1 || (j > 0 && target <= left + tolerance) {
            (0., 0)
        } else if target >= start - tolerance {
            (
                depth,
                if j == 0 {
                    first_count(wet, split)
                } else {
                    split
                },
            )
        } else {
            let fine = target - left;
            (fine, first_count(fine / depths[N - 1], split))
        };
        Partition {
            depth,
            fine,
            count,
            coarse: usize::from(fine < depth),
        }
    });
    for parent in parents {
        for i in [0, parent.len() - 1] {
            let width = parent.layer(i).0;
            if width <= 0. || !(0.5 * width).is_normal() {
                return Err(Error::ArithmeticFailure);
            }
        }
    }
    Ok(parents)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voxel_material::viscosity::cut::strip::Strip;

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 2e-14, "{a:.17} vs {b:.17}");
    }

    #[test]
    fn taper_respects_the_fine_band_and_parent_boundaries() {
        let mut p = partition([0.5, 1., 1., 1.], 1., 0.5, 16, Some(0.5)).unwrap();
        let old = p;
        taper(&mut p, 16).unwrap();
        assert_eq!(p.map(Partition::len), [8, 3, 1, 1]);
        for i in 0..8 {
            assert_eq!(p[0].layer(i), old[0].layer(i));
        }
        for i in 0..3 {
            let (width, left) = p[1].layer(i);
            close(width, (1 << i) as f64 / 7.);
            close(left, ((1 << i) - 1) as f64 / 7.);
        }
        // A fractional final fine parent can carry both spacings.
        let mut p = partition([1.; 4], 1., 1., 32, Some(0.25)).unwrap();
        taper(&mut p, 32).unwrap();
        assert_eq!(p.map(Partition::len), [12, 1, 1, 1]);
        assert_eq!(p[0].layer(7), (1. / 32., 7. / 32.));
        assert_eq!(p[0].layer(8), (0.05, 0.25));
        assert_eq!(p[3].layer(0), (1., 0.));
    }

    #[test]
    fn physical_transition_preserves_volumes_and_interface_quadrature() {
        check_transition(false);
        check_transition(true);
    }

    fn check_transition(tapered: bool) {
        for n in [64, 96, 128] {
            let h = 1. / n as f64;
            for wet in [1. / 4096., 0.16, 0.88, 1.] {
                for split in [2, 7, 24, 32] {
                    for target in [
                        0.005,
                        0.0078125,
                        0.015625,
                        wet * h,
                        (wet + 1.) * h,
                        (wet + 1.999) * h,
                    ] {
                        let mass = [wet, 1., 1., 1.].map(|v| v * h * 1.75);
                        let mut parents = partition(mass, 1.75, wet, split, Some(target)).unwrap();
                        if tapered {
                            taper(&mut parents, split).unwrap();
                        }
                        let mut strip = Strip {
                            layers: Vec::with_capacity(3 * split + 2),
                            depth: [0.; 4],
                            rho: 1.75,
                            mu: 0.001,
                        };
                        strip.reset(parents).unwrap();
                        let mut x = 0.;
                        let mut volume = [0.; 4];
                        let mut integrated = [0.; 4];
                        let mut previous = 0.;
                        let mut found = false;
                        for layer in &strip.layers {
                            let j = layer.parent;
                            // Compare each interpolation to physical coordinates
                            // reconstructed by summing the actual fine volumes.
                            if (x - target).abs() < 1e-15 {
                                found = true;
                            }
                            if x >= target - 1e-15 && !tapered {
                                close(x + layer.width, (wet + j as f64) * h);
                            } else if x < target - 1e-15 {
                                assert!(layer.width <= 1.5 * h / split as f64 + 1e-15);
                            }
                            assert!(layer.width > 0.);
                            assert!(x + layer.width <= (wet + j as f64) * h + 1e-15);
                            let start = if j == 0 {
                                0.
                            } else {
                                (wet + (j - 1) as f64) * h
                            };
                            let end = (wet + j as f64) * h;
                            close(layer.distance, 0.5 * (previous + layer.width));
                            close(layer.transverse[j], (end - x) / (end - start));
                            close(layer.transverse.iter().sum(), 1.);
                            for (weight, w) in integrated.iter_mut().zip(layer.transverse) {
                                *weight += w * layer.distance;
                            }
                            volume[j] += layer.width;
                            x += layer.width;
                            previous = layer.width;
                        }
                        assert!(found, "missed {target} at grid {n}, wet {wet}");
                        for j in 0..4 {
                            close(1.75 * volume[j], mass[j]);
                            if j > 0 {
                                close(integrated[j], 0.5 * (volume[j - 1] + volume[j]));
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn coincidence_within_roundoff_has_no_extra_layer() {
        let counts = |depth| {
            partition([0.2, 1., 1., 1.], 1., 0.2, 10, Some(depth))
                .unwrap()
                .map(Partition::len)
        };
        for d in [-1e-15, 0., 1e-15] {
            assert_eq!(counts(0.2 + d), [2, 1, 1, 1]);
            assert_eq!(counts(1.2 + d), [2, 10, 1, 1]);
            assert_eq!(counts(2.2 + d), [2, 10, 10, 1]);
        }
        assert_eq!(counts(0.05), [2, 1, 1, 1]);
        assert_eq!(counts(0.5), [2, 4, 1, 1]);
        assert_eq!(counts(1.999), [2, 10, 9, 1]);
    }
}
