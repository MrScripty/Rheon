//! Integrate only between geometric contact events. With a translation
//! the clipping planes have fixed normals and affine offsets, so every
//! clipped vertex is affine in time. Projected area is quadratic, and
//! each first moment is at most cubic. Two Gauss points suffice exactly.
use super::raster::Envelope;
use super::{Bounds, Invalid, Moments, Result, Sum, Triangle, Work};

// Positive nodes and weights on [-1,1], paired by symmetry.
const TWO: [[f64; 2]; 1] = [[0.5773502691896257, 1.]];
const FOUR: [[f64; 2]; 2] = [
    [0.33998104358485626, 0.6521451548625461],
    [0.8611363115940526, 0.34785484513745385],
];
const EIGHT: [[f64; 2]; 4] = [
    [0.1834346424956498, 0.362683783378362],
    [0.525532409916329, 0.31370664587788727],
    [0.7966664774136267, 0.22238103445337448],
    [0.9602898564975363, 0.10122853629037626],
];

/// The first index selects a projection, the second the quantities to
/// integrate together. A PLIC query needs one projection of two areas.
pub(super) fn interval<const D: usize, const N: usize>(
    span: [f64; 2],
    angle: f64,
    mut sample: impl FnMut(f64) -> Result<[[f64; N]; D]>,
) -> Result<[[f64; N]; D]> {
    if angle == 0. {
        gauss(span, &TWO, &mut sample)
    } else {
        rotating(span, 0, &mut sample)
    }
}

fn gauss<const D: usize, const N: usize>(
    span: [f64; 2],
    rule: &[[f64; 2]],
    sample: &mut impl FnMut(f64) -> Result<[[f64; N]; D]>,
) -> Result<[[f64; N]; D]> {
    let mid = 0.5 * (span[0] + span[1]);
    let half = 0.5 * (span[1] - span[0]);
    let mut result = [[0.; N]; D];
    for &[x, w] in rule {
        for t in [mid - x * half, mid + x * half] {
            let values = sample(t)?;
            for (sum, v) in result
                .iter_mut()
                .flatten()
                .zip(values.into_iter().flatten())
            {
                *sum += half * w * v;
            }
        }
    }
    Ok(result)
}

fn rotating<const D: usize, const N: usize>(
    span: [f64; 2],
    depth: u32,
    sample: &mut impl FnMut(f64) -> Result<[[f64; N]; D]>,
) -> Result<[[f64; N]; D]> {
    let coarse = gauss(span, &TWO, sample)?;
    let middle = gauss(span, &FOUR, sample)?;
    // Check every component, including time. Refine any unresolved
    // rational clipping intersection. A separate face-prefix and
    // rigid-volume check follows assembly of the fine estimates.
    let agree = |a: &[[f64; N]; D], b: &[[f64; N]; D], relative: f64| {
        let tolerance = relative * (span[1] - span[0]) + 2. * f64::EPSILON;
        let mut pairs = a.iter().flatten().zip(b.iter().flatten());
        pairs.all(|(a, b)| (a - b).abs() <= tolerance)
    };
    // The integrand is smooth between events. Twice the points then square
    // the error, so the finer rule is far better than this difference.
    if agree(&coarse, &middle, 1e-7) {
        return Ok(middle);
    }
    let fine = gauss(span, &EIGHT, sample)?;
    if agree(&middle, &fine, 1e-10) {
        return Ok(fine);
    }
    if depth == 20 {
        return Err(Invalid::InsufficientPrecision.into());
    }
    let mid = 0.5 * (span[0] + span[1]);
    let mut left = rotating([span[0], mid], depth + 1, sample)?;
    let right = rotating([mid, span[1]], depth + 1, sample)?;
    for (a, b) in left.iter_mut().flatten().zip(right.into_iter().flatten()) {
        *a += b;
    }
    Ok(left)
}

impl Triangle<'_> {
    pub(super) fn integrate(
        &self,
        bounds: Bounds,
        envelope: &Envelope,
        work: &mut Work<'_>,
    ) -> Result<Moments> {
        // A fixed member of a moving collection has constant spatial
        // moments and a zero first moment about the temporal midpoint.
        if self.motion.angle == 0. && self.motion.shift == [0.; 3] {
            return self.sample(bounds, 0.5, work);
        }
        let events = self.events(bounds, envelope, work)?;
        let mut sums = [[Sum::default(); 4]; 3];
        for pair in events.times().windows(2) {
            let span = [pair[0], pair[1]];
            // Topology is fixed inside the interval. Empty pieces stay
            // empty, including broad-phase neighbours of a thin triangle.
            if self.sample(bounds, 0.5 * (span[0] + span[1]), work)? == [[0.; 4]; 3] {
                continue;
            }
            let step = interval(span, self.motion.angle, |t| self.sample(bounds, t, work))?;
            for (sum, x) in sums.iter_mut().flatten().zip(step.into_iter().flatten()) {
                sum.add(x);
            }
        }
        Ok(sums.map(|v| v.map(Sum::value)))
    }
}
