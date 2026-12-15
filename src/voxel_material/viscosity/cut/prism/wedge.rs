//! Match aperture means of a continuous, piecewise linear no-slip profile.
use super::{Axis, CutCellGeometry, CutCellWall, Legs, Sampling};

// Return wet fraction and first moment of max(0, f, g) on the unit
// interval. The two affine functions are given by their endpoint values.
// A face can have two disjoint wet segments on opposite sides of a tip.
fn moment([f, g]: [[f64; 2]; 2]) -> (f64, f64) {
    fn positive(a: f64, b: f64, width: f64) -> (f64, f64) {
        if a.max(b) <= 0. {
            (0., 0.)
        } else if a.min(b) >= 0. {
            (width, width * (0.5 * a + 0.5 * b))
        } else {
            let wet = width * (a.max(b) / (a - b).abs());
            (wet, wet * (0.5 * a.max(b)))
        }
    }
    let lo = f[0].max(g[0]);
    let hi = f[1].max(g[1]);
    let a = f[0] - g[0];
    let b = f[1] - g[1];
    if (a > 0. && b < 0.) || (a < 0. && b > 0.) {
        let t = a / (a - b);
        let cross = (1. - t) * f[0] + t * f[1];
        let (x, u) = positive(lo, cross, t);
        let (y, v) = positive(cross, hi, 1. - t);
        (x + y, u + v)
    } else {
        positive(lo, hi, 1.)
    }
}

// The common offset must be attainable by convex interpolation in
// each component. A closed face carries no sample and gets zero weight.
fn blend(means: [Option<f64>; 2], distance: f64, tol: f64) -> Option<f64> {
    match means {
        [None, None] => None,
        [Some(d), None] | [None, Some(d)] => {
            ((d - distance).abs() <= tol).then_some(f64::from(means[0].is_none()))
        }
        [Some(lo), Some(hi)] => {
            if distance < lo.min(hi) - tol || distance > lo.max(hi) + tol {
                None
            } else if (hi - lo).abs() <= tol {
                Some(0.5)
            } else {
                Some(((distance - lo) / (hi - lo)).clamp(0., 1.))
            }
        }
    }
}

pub(super) fn sample(
    cut: &CutCellGeometry,
    pair: [&CutCellWall; 2],
    cell: [usize; 3],
    span: usize,
) -> Option<Legs> {
    let grid = cut.geometry();
    let h = grid.spacing();
    let centre = grid.cell_position(cell)?;
    let a = (span + 1) % 3;
    let b = (span + 2) % 3;
    let planes = pair.map(|wall| {
        let s = wall.area_vector_m2;
        let area = s[a].hypot(s[b]);
        let n = s.map(|x| x / area);
        let offset =
            n[a] * (centre[a] - wall.centroid_m[a]) + n[b] * (centre[b] - wall.centroid_m[b]);
        (n, offset)
    });
    // Two independent planes meeting *inside* the cell. Parallel
    // fragments and two separate cuts of the same cell are ineligible.
    let [(n, u), (m, v)] = planes;
    let det = n[a] * m[b] - n[b] * m[a];
    if det.abs() <= 1e-10 {
        return None;
    }
    let x = (n[b] * v - m[b] * u) / det;
    let y = (m[a] * u - n[a] * v) / det;
    if x.abs() >= 0.5 * h[a] || y.abs() >= 0.5 * h[b] {
        return None;
    }
    let mut means = [[None; 2]; 3];
    let mut distance: f64 = 0.;
    for (d, t) in [(a, b), (b, a)] {
        let axis = Axis::ALL[d];
        let mut nearest = f64::INFINITY;
        for (side, sample) in means[d].iter_mut().enumerate() {
            let mut face = cell;
            face[d] += side;
            let wet = cut.open_areas(axis)[grid.face_index(axis, face)?] / (h[t] * h[span]);
            let (width, integral) = moment(planes.map(|(normal, offset)| {
                let mid = offset + (side as f64 - 0.5) * h[d] * normal[d];
                let half = 0.5 * h[t] * normal[t];
                [mid - half, mid + half]
            }));
            // The patch centres are stored in world coordinates. On
            // translated meshes a lost low bit can halve a sliver's
            // reconstructed width. Check relative to the actual opening
            // before normalising its first moment.
            let tolerance = if wet > 0. { 1e-10 * wet } else { 1e-10 };
            if !width.is_finite() || (wet - width).abs() > tolerance {
                return None;
            }
            if wet > 0. {
                let mean = integral / wet;
                if !mean.is_normal() || mean <= 0. {
                    return None;
                }
                *sample = Some(mean);
                nearest = nearest.min(mean);
            }
        }
        distance = distance.max(nearest);
    }
    if !distance.is_normal() {
        return None;
    }
    let mut high = [0.; 3];
    for d in [a, b] {
        high[d] = blend(means[d], distance, 1e-10 * distance)?;
    }
    Some(Legs {
        span,
        distance,
        sampling: Sampling::Wedge { cell, high },
    })
}

#[cfg(test)]
mod tests;
