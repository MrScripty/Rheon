//! Exact aperture averages in the unit cube with the translated cut bracket.
use super::{AXES, Fields, G, H, Result};
use rheon::CutCellGeometry;

// Curl of A = DIRECTION * SCALE * f(x) g(y) k(z), with each factor
// the squared product of distances to all wall planes on its axis.
// This kills all three velocities at a wall, including the tangents.
// With distances in metres, the peak component is about 0.01 m/s.
const DIRECTION: [f64; 3] = [0.8, -0.6, 1.];
const SCALE: f64 = 3.0e10;

pub(super) fn velocity(cut: &CutCellGeometry, shift_cells: f64) -> Result<Fields> {
    averages(cut, shift_cells, |[_, j, k], normal, a, b| {
        SCALE
            * normal.factor
            * (DIRECTION[k] * a.change * b.integral - DIRECTION[j] * a.integral * b.change)
    })
}

pub(super) fn gradient(cut: &CutCellGeometry, shift_cells: f64) -> Result<Fields> {
    averages(cut, shift_cells, |[i, j, k], normal, a, b| {
        // The affine derivative integrates exactly at a rectangle's centre.
        (G[i] + H[i][i] * normal.x + H[i][j] * a.mid.x + H[i][k] * b.mid.x) * a.width * b.width
    })
}

struct Point {
    x: f64,
    factor: f64,
    // Bit 0 is the arm along X, bit 1 the arm along Y. A point in
    // space is blocked if one arm contains all three coordinates.
    arms: u8,
}

struct Segment {
    mid: Point,
    width: f64,
    change: f64,
    integral: f64,
}

struct Line {
    planes: Vec<Point>,
    cells: Vec<Vec<Segment>>,
}

fn line(d: usize, n: usize, h: f64, shift_m: f64) -> Line {
    // Use the same grid incidence convention as cut-cell clipping.
    let plane = |x: f64| {
        let q = x / h;
        if (q - q.round()).abs() <= 16. * f64::EPSILON * q.abs().max(1.) {
            q.round() * h
        } else {
            x
        }
    };
    let walls: Vec<f64> = match d {
        0 => [0.21, 0.42, 0.79].map(|x| plane(x + shift_m)).into(),
        1 => [0.21, 0.42, 0.79].map(plane).into(),
        _ => [0.28, 0.72].map(plane).into(),
    };
    let mut roots = vec![0., plane(1.)];
    roots.extend(&walls);
    let factor = |x: f64| roots.iter().map(|r| x - r).product::<f64>().powi(2);
    let sample = |x: f64| Point {
        x,
        factor: factor(x),
        arms: if x < walls[0] || x > walls[walls.len() - 1] {
            0
        } else if d == 2 || x <= walls[1] {
            3
        } else {
            1 << d
        },
    };
    let planes: Vec<_> = (0..=n).map(|i| sample(i as f64 * h)).collect();
    let mut cells = Vec::with_capacity(n);
    for ends in planes.windows(2) {
        let (lo, hi) = (ends[0].x, ends[1].x);
        let mut parts = Vec::new();
        let mut a = lo;
        for b in walls
            .iter()
            .copied()
            .filter(|&x| lo < x && x < hi)
            .chain([hi])
        {
            let mid = sample((a + b) / 2.);
            parts.push(Segment {
                width: b - a,
                change: factor(b) - factor(a),
                integral: integrate(&roots, mid.x, b - a),
                mid,
            });
            a = b;
        }
        cells.push(parts);
    }
    Line { planes, cells }
}

// Expand the degree ≤10 polynomial about the segment centre. Odd
// moments vanish. Compute this only on the three 1D grids.
fn integrate(roots: &[f64], mid: f64, width: f64) -> f64 {
    let mut c = [0.; 11];
    c[0] = 1.;
    for (i, r) in roots.iter().chain(roots).enumerate() {
        for k in (1..=i + 1).rev() {
            c[k] = c[k] * (mid - r) + c[k - 1] * width / 2.;
        }
        c[0] *= mid - r;
    }
    width
        * (0..=10)
            .step_by(2)
            .map(|k| c[k] / (k + 1) as f64)
            .sum::<f64>()
}

fn averages(
    cut: &CutCellGeometry,
    shift_cells: f64,
    integral: impl Fn([usize; 3], &Point, &Segment, &Segment) -> f64,
) -> Result<Fields> {
    let grid = cut.geometry();
    let h = grid.spacing();
    let n = grid.counts();
    let lines = [0, 1, 2].map(|d| line(d, n[d], h[d], shift_cells * h[0]));
    let mut fields = AXES.map(|axis| vec![0.; grid.face_len(axis)]);
    for (d, axis) in AXES.into_iter().enumerate() {
        let (j, k) = ((d + 1) % 3, (d + 2) % 3);
        let [nx, ny, _] = grid.face_counts(axis);
        for (f, &area) in cut.open_areas(axis).iter().enumerate() {
            let p = [f % nx, f / nx % ny, f / (nx * ny)];
            if p[d] == 0 || p[d] == n[d] || area == 0. {
                continue;
            }
            let normal = &lines[d].planes[p[d]];
            let mut open = 0.;
            let mut total = 0.;
            for a in &lines[j].cells[p[j]] {
                for b in &lines[k].cells[p[k]] {
                    if normal.arms & a.mid.arms & b.mid.arms == 0 {
                        open += a.width * b.width;
                        total += integral([d, j, k], normal, a, b);
                    }
                }
            }
            if (open - area).abs() > 1e-11 * h[j] * h[k] {
                return Err(format!("bracket aperture mismatch at {axis:?} {p:?}").into());
            }
            fields[d][f] = total / area;
        }
    }
    Ok(fields)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture;

    #[test]
    fn velocity_balances_every_wet_cell_and_moves_through_partial_faces() -> Result<()> {
        let n = 32;
        let h = 1. / n as f64;
        // The last placement puts the left bracket wall exactly at X = 7h.
        for shift in [-0.25, 0., 0.5, 0.28] {
            let owner = fixture(n, shift)?;
            let cut = owner.state().cut_cell_geometry().unwrap();
            let grid = cut.geometry();
            let u = velocity(cut, shift)?;
            let g = gradient(cut, shift)?;
            let mut peak = 0_f64;
            for (d, axis) in AXES.into_iter().enumerate() {
                let [nx, ny, _] = grid.face_counts(axis);
                let mut partial = 0_f64;
                for (f, &area) in cut.open_areas(axis).iter().enumerate() {
                    let p = [f % nx, f / nx % ny, f / (nx * ny)];
                    if area == 0. || p[d] == 0 || p[d] == n {
                        assert_eq!((u[d][f], g[d][f]), (0., 0.));
                    } else if area < 0.999 * h * h {
                        partial = partial.max(u[d][f].abs());
                    }
                    if shift == 0.28 && d == 0 && p[0] == 7 {
                        assert_eq!(u[d][f], 0.);
                    }
                    peak = peak.max(u[d][f].abs());
                }
                assert!(partial > 1e-8, "{axis:?} partial speed {partial}");
            }
            assert!((0.008..0.012).contains(&peak), "peak {peak} m/s");
            for (i, &volume) in cut.fluid_volumes().iter().enumerate() {
                if volume == 0. {
                    continue;
                }
                let p = [i % n, i / n % n, i / (n * n)];
                let mut flux = 0.;
                for (d, axis) in AXES.into_iter().enumerate() {
                    let through = |q| {
                        let f = grid.face_index(axis, q).unwrap();
                        cut.open_areas(axis)[f] * u[d][f]
                    };
                    let mut high = p;
                    high[d] += 1;
                    flux += through(high) - through(p);
                }
                let divergence = flux / volume;
                assert!(
                    divergence.abs() < 1e-12,
                    "{p:?} shift {shift} divergence {divergence}"
                );
            }
        }
        Ok(())
    }

    // Direct pointwise curl using the logarithmic derivative. The sampled
    // nodes are strictly away from the roots. Six Gauss points per interval
    // integrate up to degree eleven, including the undifferentiated factor.
    fn sample([x, y, z]: [f64; 3], shift: f64) -> ([f64; 3], [f64; 3]) {
        let dx = [
            x,
            x - 0.21 - shift,
            x - 0.42 - shift,
            x - 0.79 - shift,
            x - 1.,
        ];
        let dy = [y, y - 0.21, y - 0.42, y - 0.79, y - 1.];
        let dz = [z, z - 0.28, z - 0.72, z - 1.];
        let psi = 3.0e10 * dx.iter().chain(&dy).chain(&dz).product::<f64>().powi(2);
        let [a, b, c] = [&dx[..], &dy[..], &dz[..]]
            .map(|r| 2. * psi * r.iter().map(|t| t.recip()).sum::<f64>());
        (
            [b + 0.6 * c, 0.8 * c - a, -0.6 * a - 0.8 * b],
            [
                1.1 + 0.7 * x + 0.51 * y - 0.28 * z,
                -0.43 + 0.51 * x - 0.5 * y + 0.36 * z,
                0.61 - 0.28 * x + 0.36 * y + 0.9 * z,
            ],
        )
    }

    fn gauss([lo, hi]: [f64; 2]) -> impl Iterator<Item = (f64, f64)> {
        let width = (hi - lo) / 2.;
        [
            (0.2386191860831969, 0.467913934572691),
            (0.6612093864662645, 0.3607615730481386),
            (0.932469514203152, 0.1713244923791704),
        ]
        .into_iter()
        .flat_map(move |(x, w)| [-x, x].map(|t| ((lo + hi) / 2. + width * t, width * w)))
    }

    #[test]
    fn aperture_averages_match_direct_quadrature_on_each_axis() -> Result<()> {
        let h = 1. / 32.;
        let shift = h / 2.;
        let owner = fixture(32, 0.5)?;
        let cut = owner.state().cut_cell_geometry().unwrap();
        let u = velocity(cut, 0.5)?;
        let g = gradient(cut, 0.5)?;
        // Explicit open rectangles for an L-shaped aperture, a strip of
        // width 0.06h, and the inside corner (3.36% of a full face).
        let cases = [
            (
                [20, 13, 8],
                vec![
                    [[0.42, 14. * h], [8. * h, 9. * h]],
                    [[13. * h, 0.42], [8. * h, 0.28]],
                ],
            ),
            (
                [13, 20, 15],
                vec![[[15. * h, 16. * h], [0.42 + shift, 14. * h]]],
            ),
            (
                [13, 13, 15],
                vec![[[0.42 + shift, 14. * h], [0.42, 14. * h]]],
            ),
        ];
        for (d, (p, rectangles)) in cases.into_iter().enumerate() {
            let f = cut.geometry().face_index(AXES[d], p).unwrap();
            let (mut area, mut speed, mut derivative) = (0., 0., 0.);
            for [a, b] in rectangles {
                for (s, w) in gauss(a) {
                    for (t, v) in gauss(b) {
                        let mut x = p.map(|i| i as f64 * h);
                        x[(d + 1) % 3] = s;
                        x[(d + 2) % 3] = t;
                        let (curl, grad) = sample(x, shift);
                        area += w * v;
                        speed += w * v * curl[d];
                        derivative += w * v * grad[d];
                    }
                }
            }
            assert!((area - cut.open_areas(AXES[d])[f]).abs() < 1e-13 * h * h);
            assert!((u[d][f] - speed / area).abs() < 1e-15, "{p:?}");
            assert!((g[d][f] - derivative / area).abs() < 2e-12, "{p:?}");
        }
        Ok(())
    }
}
