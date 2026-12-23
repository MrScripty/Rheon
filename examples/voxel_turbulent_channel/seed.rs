//! Initial conditions in friction units. The wall law and perturbations
//! are used only at startup. The solver subsequently evolves all faces.
use rheon::{Axis, GridGeometry};
use std::f64::consts::TAU;

// Reichardt's smooth-wall profile, κ = 0.41.
// https://www.cfd-online.com/Wiki/Reichardt_profile
fn mean(y: f64, re_tau: f64) -> f64 {
    let s = y.min(2. - y);
    // Round off the two reflected profiles so the centreline slope vanishes.
    let p = re_tau * (s - s.powi(8) / 8.);
    (0.41 * p).ln_1p() / 0.41 + 7.8 * (-(-p / 11.).exp_m1() - p / 11. * (-p / 3.).exp())
}

// SplitMix64 gives reproducible phase offsets even for neighbouring seeds.
fn phase(seed: &mut u64) -> f64 {
    *seed = seed.wrapping_add(0x9e3779b97f4a7c15);
    let mut x = *seed;
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
    ((x ^ (x >> 31)) >> 11) as f64 * (TAU / (1u64 << 53) as f64)
}

/// Staggered face values for a channel with a 2 m gap. Rows of the
/// streamwise mean use two-point Gauss integration across the slab.
/// The perturbation is the discrete curl of edge potentials (Ax, Ay, 0).
/// Ax vanishes quadratically and Ay linearly at both walls.
pub(super) fn waves(
    grid: &GridGeometry,
    re_tau: f64,
    amplitude: f64,
    mut seed: u64,
    tile: Option<bool>,
) -> impl Fn(Axis, [usize; 3]) -> f64 + use<> {
    let [nx, ny, nz] = grid.counts();
    let [dx, dy, dz] = grid.spacing();
    let profile: Vec<_> = (0..ny)
        .map(|j| {
            let y = (j.min(ny - 1 - j) as f64 + 0.5) * dy;
            let h = dy / 12_f64.sqrt();
            (mean(y - h, re_tau) + mean(y + h, re_tau)) * 0.5
        })
        .collect();

    // Streamwise rolls and oblique waves. Keep each retained wave's
    // phase fixed when refining a grid across its Nyquist threshold.
    let mut modes = Vec::new();
    for (m, n) in [
        (0, 2i32),
        (1, -3),
        (2, 2),
        (3, -2),
        (0, 6),
        (2, 5),
        (3, -6),
        (4, 7),
    ] {
        let angle = phase(&mut seed);
        // The large box is twice as long and 3/2 as wide. Even spanwise
        // modes repeat exactly in both boxes at matching tangential spacing.
        if tile.is_some() && n % 2 != 0 {
            continue;
        }
        let (m, n) = if tile == Some(true) {
            (2 * m, 3 * n / 2)
        } else {
            (m, n)
        };
        if amplitude == 0. || 2 * m >= nx || 2 * n.unsigned_abs() as usize >= nz {
            continue;
        }
        let a = TAU * m as f64 / nx as f64;
        let b = TAU * n as f64 / nz as f64;
        // Central difference symbols between edges and faces.
        let kx = 2. * (a / 2.).sin() / dx;
        let kz = 2. * (b / 2.).sin() / dz;
        // Shorter spanwise waves peak closer to the walls.
        let width = if n.abs() < 4 { 0.8 } else { 0.32 };
        let envelope = |y: f64| {
            let t = y * (2. - y) / width;
            t * (1. - t).exp()
        };
        let rolls: Vec<_> = (0..=ny)
            .map(|j| {
                let y = j.min(ny - j) as f64 * dy;
                0.45 * envelope(y).powi(2)
            })
            .collect();
        let streaks: Vec<_> = (0..ny)
            .map(|j| {
                let y = (j as f64 + 0.5) * dy;
                let g = envelope(y);
                [1.2 * (1. - y) * g, 0.85 * g]
            })
            .collect();
        modes.push((a, b, angle, kx, kz, rolls, streaks));
    }

    move |axis, [i, j, k]| {
        let x = (i % nx) as f64 + if axis == Axis::X { 0. } else { 0.5 };
        let z = (k % nz) as f64 + if axis == Axis::Z { 0. } else { 0.5 };
        let mut sum = 0.;
        for (a, b, angle, kx, kz, rolls, streaks) in &modes {
            let (sin, cos) = (x * a + z * b + angle).sin_cos();
            // Ax = rolls * sin / kz. Ay combines in-phase and quadrature
            // streaks to seed negative u'v' below the centre and positive above.
            if axis == Axis::Y {
                sum += rolls[j] * cos;
            } else {
                let [p, q] = streaks[j];
                let streak = p * cos - q * sin;
                if axis == Axis::X {
                    sum -= streak;
                } else {
                    sum += (kx * streak - (rolls[j + 1] - rolls[j]) * sin / dy) / kz;
                }
            }
        }
        let base = if axis == Axis::X { profile[j] } else { 0. };
        base + amplitude * sum
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn field(
        grid: &GridGeometry,
        re: f64,
        a: f64,
        seed: u64,
    ) -> impl Fn(Axis, [usize; 3]) -> f64 + use<> {
        waves(grid, re, a, seed, None)
    }
    const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];

    fn duct(n: [u64; 3]) -> GridGeometry {
        let [x, y, z] = n.map(|v| v as f64);
        GridGeometry::new(n, [2. * TAU / x, 2. / y, TAU / z], [0.; 3]).unwrap()
    }

    #[test]
    fn matched_wavelengths_repeat_on_the_larger_periodic_domain() {
        let small = duct([32, 16, 24]);
        let full = GridGeometry::new([64, 16, 36], small.spacing(), [0.; 3]).unwrap();
        let a = waves(&small, 182.088, 1., 1, Some(false));
        let b = waves(&full, 182.088, 1., 1, Some(true));
        let mut peak = 0_f64;
        for k in 0..36 {
            for j in [0, 1, 6, 15] {
                for i in 0..64 {
                    for axis in AXES {
                        let x = a(axis, [i % 32, j, k % 24]);
                        let y = b(axis, [i, j, k]);
                        assert!((x - y).abs() < 2e-13, "{axis:?} {i} {j} {k}, {x} {y}");
                        if axis == Axis::Y {
                            peak = peak.max(y.abs())
                        }
                    }
                }
            }
        }
        assert!(peak > 0.3);
    }

    #[test]
    fn smooth_mean_has_the_wall_slope_and_zero_centreline_shear() {
        let h = 1e-8;
        for re in [90., 180., 395.] {
            assert_eq!(mean(0., re), 0.);
            assert_eq!(mean(2., re), 0.);
            assert!((mean(h, re) / (re * h) - 1.).abs() < 1e-6);
            assert!(((mean(1., re) - mean(1. - h, re)) / h).abs() < 1e-5);
        }
        let f = field(&duct([12, 48, 8]), 180., 0., 7);
        let mut previous = 0.;
        for j in 0..24 {
            let u = f(Axis::X, [0, j, 0]);
            assert!(u > previous);
            previous = u;
            assert_eq!(u, f(Axis::X, [7, 47 - j, 4]));
            assert_eq!(f(Axis::Y, [5, j, 3]), 0.);
            assert_eq!(f(Axis::Z, [2, j, 6]), 0.);
        }
    }

    #[test]
    fn face_fluxes_balance_including_wall_cells_and_periodic_seams() {
        for shape in [[8, 8, 8], [9, 17, 15], [32, 48, 24]] {
            let grid = duct(shape);
            let [nx, ny, nz] = grid.counts();
            let h = grid.spacing();
            let f = field(&grid, 180., 1., u64::MAX);
            for k in 0..nz {
                for i in 0..nx {
                    assert_eq!(f(Axis::Y, [i, 0, k]), 0.);
                    assert_eq!(f(Axis::Y, [i, ny, k]), 0.);
                    for j in 0..ny {
                        let p = [i, j, k];
                        if i == 0 {
                            assert_eq!(f(Axis::X, p), f(Axis::X, [nx, j, k]));
                        }
                        if k == 0 {
                            assert_eq!(f(Axis::Z, p), f(Axis::Z, [i, j, nz]));
                        }
                        let mut divergence = 0.;
                        for (d, a) in AXES.into_iter().enumerate() {
                            let mut high = p;
                            high[d] += 1;
                            divergence += (f(a, high) - f(a, p)) / h[d];
                        }
                        assert!(divergence.abs() < 1e-12);
                    }
                }
            }
        }
    }

    #[test]
    fn seed_changes_phases_without_changing_plane_means() {
        let grid = duct([16; 3]);
        let base = field(&grid, 180., 0., 0);
        let first = field(&grid, 180., 1., 0);
        let other = field(&grid, 180., 1., 1);
        let half = field(&grid, 180., 0.5, 1);
        let mut energy = [0.; 3];
        for j in 0..16 {
            let mut sum = [0.; 3];
            let mut uv = 0.;
            for i in 0..16 {
                for k in 0..16 {
                    let p = [i, j, k];
                    let mut velocity = [0.; 3];
                    for (d, a) in AXES.into_iter().enumerate() {
                        let du = other(a, p) - base(a, p);
                        assert!((2. * (half(a, p) - base(a, p)) - du).abs() < 1e-14);
                        sum[d] += du;
                        energy[d] += du * du;
                        let mut high = p;
                        high[d] += 1;
                        velocity[d] = (du + other(a, high) - base(a, high)) * 0.5;
                    }
                    uv += velocity[0] * velocity[1];
                }
            }
            assert!(sum.iter().all(|s| (s / 256.).abs() < 1e-13));
            assert!(if j < 8 { uv < 0. } else { uv > 0. });
        }
        for (d, a) in AXES.into_iter().enumerate() {
            let p = [2, 3, 7];
            assert_ne!(first(a, p), other(a, p));
            assert_ne!(other(a, p), other(a, [3, 3, 7]));
            assert!((0.4..2.5).contains(&(energy[d] / 4096.).sqrt()));
        }
    }
}
