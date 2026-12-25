//! Centroid of the open part of a face from its area and the wall direction.

/// Centroid in the unit square of the part of size `open` on the positive
/// side of a line with this normal.
pub(super) fn centroid(normal: [f64; 2], open: f64) -> [f64; 2] {
    let size = normal[0].abs() + normal[1].abs();
    if size == 0. || open >= 1. {
        return [0.5; 2];
    }
    // Measure from the corner deepest in the fluid. The larger share first.
    let [x, y] = normal.map(|n| n.abs() / size);
    let swap = y > x;
    let (p, q) = if swap { (y, x) } else { (x, y) };
    let corner = if 2. * p * open <= q {
        // A triangle in the corner.
        let reach = (2. * p * q * open).sqrt();
        [reach / (3. * p), reach / (3. * q)]
    } else if 2. * p * (1. - open) <= q {
        // All but a triangle in the opposite corner.
        let closed = 1. - open;
        let reach = (2. * p * q * closed).sqrt();
        [p, q].map(|n| {
            let cut = if n > 0. { reach / (3. * n) } else { 0. };
            (0.5 - closed * (1. - cut)) / open
        })
    } else {
        // The line crosses both sides along the larger share.
        let reach = p * open + 0.5 * q;
        [
            (reach * (reach - q) + q * q / 3.) / (2. * p * p * open),
            (0.5 * reach - q / 3.) / (p * open),
        ]
    };
    let [a, b] = if swap { [corner[1], corner[0]] } else { corner };
    let flip = |n: f64, at: f64| if n > 0. { 1. - at } else { at };
    [flip(normal[0], a), flip(normal[1], b)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_centroid_matches_a_sampled_opening_for_every_direction() {
        const N: usize = 600;
        for step in 0..24 {
            let (s, c) = (step as f64 * std::f64::consts::TAU / 24. + 0.01).sin_cos();
            let mut points = (0..N * N)
                .map(|i| [i % N, i / N].map(|k| (k as f64 + 0.5) / N as f64))
                .collect::<Vec<_>>();
            let depth = |p: &[f64; 2]| c * p[0] + s * p[1];
            points.sort_by(|a, b| depth(b).total_cmp(&depth(a)));
            for open in [0.05, 0.2, 0.5, 0.8, 0.97] {
                let wet = &points[..(open * (N * N) as f64) as usize];
                let found = centroid([c, s], open);
                for d in 0..2 {
                    let mean = wet.iter().map(|p| p[d]).sum::<f64>() / wet.len() as f64;
                    assert!((found[d] - mean).abs() < 5e-3, "{step} {open} {d}");
                }
            }
        }
        assert_eq!(centroid([0., 0.], 0.3), [0.5; 2]);
        assert_eq!(centroid([1., 0.], 0.5), [0.75, 0.5]);
        assert_eq!(centroid([0., -1.], 0.5), [0.5, 0.25]);
    }
}
