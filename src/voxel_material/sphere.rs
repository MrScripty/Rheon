//! Cell averages for spherical drops and gas pockets on a Cartesian grid.
use super::{
    VoxelMaterialError as Error, allocate, capacity, check_limit, divide, multiply, payload,
};
use crate::GridGeometry;

/// Fraction of each full Cartesian cell inside a sphere, in X-fast order.
///
/// The center is in world coordinates (m). The sphere is clipped at domain
/// faces without periodic images. This computes the initial condition only.
/// For a gas pocket in water, set the liquid fraction to one minus this
/// value in the submerged region. Exclude solids separately. This operation
/// does not integrate a sphere against the fluid part of a cut voxel.
///
/// The memory limit covers the returned array. The calculation uses
/// analytic disk sections and numerical quadrature across each boundary
/// cell. There is no adjustment to enforce a global volume.
pub fn sphere_fractions(
    grid: &GridGeometry,
    center_m: [f64; 3],
    radius_m: f64,
    memory_limit: usize,
) -> Result<Vec<f64>, Error> {
    if !radius_m.is_normal() || radius_m <= 0. || center_m.iter().any(|c| !c.is_finite()) {
        return Err(Error::InvalidSettings);
    }
    check_limit(payload(1, 0, grid)?, memory_limit)?;
    let mut field = allocate(grid.cell_len())?;
    check_limit(capacity([&field].into_iter())?, memory_limit)?;
    // Work in units of the radius. Subtract the center only once, so
    // neighboring cells share identical end points even far from the origin.
    let mut start = [0.; 3];
    let mut h = [0.; 3];
    for d in 0..3 {
        start[d] = divide(grid.origin()[d] - center_m[d], radius_m)?;
        h[d] = divide(grid.spacing()[d], radius_m)?;
    }
    let volume = multiply(multiply(h[0], h[1])?, h[2])?;
    let [nx, ny, _] = grid.counts();
    for (id, f) in field.iter_mut().enumerate() {
        let p = [id % nx, id / nx % ny, id / (nx * ny)];
        let mut bounds = [[0.; 2]; 3];
        let mut nearest = 0.;
        let mut farthest = 0.;
        for d in 0..3 {
            let ends = [p[d], p[d] + 1].map(|i| (i as f64).mul_add(h[d], start[d]));
            let [a, b] = ends;
            if !a.is_finite() || !b.is_finite() || a >= b {
                return Err(Error::ArithmeticFailure);
            }
            nearest += a.max(-b).max(0.).powi(2);
            farthest += a.abs().max(b.abs()).powi(2);
            bounds[d] = ends.map(|v| v.clamp(-1., 1.));
        }
        if nearest >= 1. {
            continue;
        }
        if farthest <= 1. {
            *f = 1.;
            continue;
        }
        let part = intersection(bounds) / volume;
        if !(-1e-9..=1. + 1e-9).contains(&part) {
            return Err(Error::ArithmeticFailure);
        }
        *f = part.clamp(0., 1.);
    }
    Ok(field)
}

// Signed area between the origin and (x,y) inside a disk of radius r.
// One strip has full height, then integrate sqrt(r²-x²) to the right edge.
fn corner(x: f64, y: f64, r: f64) -> f64 {
    let high = x.abs().min(r);
    let y0 = y.abs();
    if high == 0. || y0 == 0. {
        return 0.;
    }
    let height = |s: f64| ((r - s).max(0.) * (r + s)).sqrt();
    let split = high.min(height(y0));
    let primitive = |s: f64| {
        let t = height(s);
        0.5 * (s * t + r * r * s.atan2(t))
    };
    (split * y0 + (primitive(high) - primitive(split))).copysign(x * y)
}

// Positive half of a 24-point Gauss-Legendre rule, transformed by
// s=sin(πt/2) with its Jacobian to resolve square-root endpoints.
const RULE: [(f64, f64); 12] = [
    (0.10045063033696164, 0.19994837594676554),
    (0.29571968881434424, 0.1888243988534347),
    (0.4749153892237813, 0.16819120101057872),
    (0.6298819788473622, 0.14091958905880114),
    (0.7557155516028933, 0.11052947952351362),
    (0.8510717300380624, 0.08051056606007385),
    (0.9178320837020137, 0.05374449648049315),
    (0.960294556001908, 0.03214288518424283),
    (0.9841256733619321, 0.016530898188076376),
    (0.9953032439430657, 0.006732956754422536),
    (0.99921220568082, 0.001778601507565309),
    (0.9999714241136359, 0.0001465514320314018),
];

fn intersection([[x0, x1], [y0, y1], [z0, z1]]: [[f64; 2]; 3]) -> f64 {
    // Split each integral where a disk first touches an edge or corner.
    let mut cuts = [0.; 20];
    cuts[..2].copy_from_slice(&[z0, z1]);
    let mut len = 2;
    for x in [x0, 0., x1] {
        for y in [y0, 0., y1] {
            let z = (1. - x * x - y * y).max(0.).sqrt();
            for point in [-z, z] {
                if z0 < point && point < z1 {
                    cuts[len] = point;
                    len += 1;
                }
            }
        }
    }
    cuts[..len].sort_unstable_by(f64::total_cmp);
    let mut result = 0.;
    for pair in cuts[..len].windows(2) {
        let half = 0.5 * (pair[1] - pair[0]);
        if half == 0. {
            continue;
        }
        let mid = 0.5 * (pair[0] + pair[1]);
        for (node, weight) in RULE {
            for z in [mid - half * node, mid + half * node] {
                let r = (1. - z * z).max(0.).sqrt();
                let strip = |y| corner(x1, y, r) - corner(x0, y, r);
                result += half * weight * (strip(y1) - strip(y0));
            }
        }
    }
    result
}
