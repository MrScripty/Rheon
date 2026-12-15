//! Spatial terms for the velocity in voxel_wet_projection/flow.rs.
//! Write A = D ψ with ψ the product of squared distances to all planes.
//! Taking curl commutes with the Laplacian, so Δu = ∇(Δψ) × D.
use super::{AXES, Fields, MU, Result};
use rheon::{CutCellGeometry, CutCellWall};

const D: [f64; 3] = [0.8, -0.6, 1.];
const SCALE: f64 = 3.0e10;

fn cross(a: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| {
        let (j, k) = ((i + 1) % 3, (i + 2) % 3);
        a[j] * D[k] - a[k] * D[j]
    })
}

struct Bracket {
    x: [f64; 3],
    y: [f64; 3],
    z: [f64; 2],
}

impl Bracket {
    fn new(shift_m: f64) -> Self {
        let y = [0.21, 0.42, 0.79];
        Self {
            x: y.map(|q| q + shift_m),
            y,
            z: [0.28, 0.72],
        }
    }

    fn walls(&self) -> [&[f64]; 3] {
        [&self.x, &self.y, &self.z]
    }
}

// Expand about the midpoint to avoid subtracting nearly equal values on
// thin cuts. For a point sample lo = hi leaves just the constant terms.
fn coefficients(walls: &[f64], lo: f64, hi: f64) -> [f64; 11] {
    let centre = 0.5 * (lo + hi);
    let mut c = [0.; 11];
    c[0] = 1.;
    let roots = [0., 1.].into_iter().chain(walls.iter().copied());
    for (n, root) in roots.flat_map(|r| [r, r]).enumerate() {
        for j in (1..=n + 1).rev() {
            c[j] = (centre - root) * c[j] + c[j - 1];
        }
        c[0] *= centre - root;
    }
    c
}

// Averages of the factor and its first three derivatives.
fn moments(walls: &[f64], lo: f64, hi: f64) -> [f64; 4] {
    let c = coefficients(walls, lo, hi);
    let radius2 = ((hi - lo) / 2.).powi(2);
    std::array::from_fn(|order| {
        let mut mean = 0.;
        for j in (order..c.len()).step_by(2).rev() {
            let derivative = (0..order).fold(c[j], |s, r| s * (j - r) as f64);
            mean = mean * radius2 + derivative / (j - order + 1) as f64;
        }
        mean
    })
}

// Average P², P P' and P P'' − P'² on each 1D segment. Products have
// degree at most twenty. Odd powers integrate to zero by symmetry.
fn products(walls: &[f64], lo: f64, hi: f64) -> [f64; 3] {
    let p = coefficients(walls, lo, hi);
    let differentiate = |a: [f64; 11]| {
        std::array::from_fn(|i| a.get(i + 1).copied().unwrap_or(0.) * (i + 1) as f64)
    };
    let dp = differentiate(p);
    let ddp: [f64; 11] = differentiate(dp);
    let mut even = [[0.; 3]; 11];
    for i in 0..p.len() {
        for j in (i % 2..p.len()).step_by(2) {
            let c = &mut even[(i + j) / 2];
            c[0] += p[i] * p[j];
            c[1] += p[i] * dp[j];
            c[2] += p[i] * ddp[j] - dp[i] * dp[j];
        }
    }
    let radius2 = ((hi - lo) / 2.).powi(2);
    std::array::from_fn(|k| {
        even.iter().enumerate().rev().fold(0., |mean, (i, c)| {
            mean * radius2 + c[k] / (2 * i + 1) as f64
        })
    })
}

struct Sample<const N: usize> {
    arms: u8,
    width: f64,
    values: [f64; N],
}

struct Line<const N: usize> {
    faces: Vec<Sample<N>>,
    segments: Vec<Vec<Sample<N>>>,
}

fn line<const N: usize>(
    d: usize,
    walls: &[f64],
    n: usize,
    h: f64,
    average: fn(&[f64], f64, f64) -> [f64; N],
) -> Line<N> {
    // Treat cuts coincident with grid faces the same way as the clipper.
    let planes: Vec<_> = walls
        .iter()
        .map(|&x| {
            let q = x / h;
            if (q - q.round()).abs() <= 16. * f64::EPSILON * q.abs().max(1.) {
                q.round() * h
            } else {
                x
            }
        })
        .collect();
    let sample = |lo: f64, hi: f64| {
        let q = (lo + hi) * 0.5;
        let arms = if q < planes[0] || q > planes[planes.len() - 1] {
            0
        } else if d == 2 || q <= planes[1] {
            3
        } else {
            1 << d
        };
        Sample {
            arms,
            width: hi - lo,
            values: average(walls, lo, hi),
        }
    };
    let faces = (0..=n)
        .map(|i| sample(i as f64 * h, i as f64 * h))
        .collect();
    let segments = (0..n)
        .map(|i| {
            let (mut lo, hi) = (i as f64 * h, (i + 1) as f64 * h);
            let mut pieces = Vec::new();
            for end in planes.iter().copied().chain([hi]) {
                if end > lo && end <= hi {
                    pieces.push(sample(lo, end));
                    lo = end;
                }
            }
            pieces
        })
        .collect();
    Line { faces, segments }
}

fn averages<const N: usize>(
    cut: &CutCellGeometry,
    shift_cells: f64,
    average: fn(&[f64], f64, f64) -> [f64; N],
    scale: f64,
    evaluate: impl Fn([usize; 3], [f64; N], [f64; N], [f64; N]) -> f64,
) -> Result<Fields> {
    let grid = cut.geometry();
    let h = grid.spacing();
    let n = grid.counts();
    let bracket = Bracket::new(shift_cells * h[0]);
    let lines = [0, 1, 2].map(|d| line(d, bracket.walls()[d], n[d], h[d], average));
    let mut fields = AXES.map(|a| vec![0.; grid.face_len(a)]);
    for (d, axis) in AXES.into_iter().enumerate() {
        let (j, k) = ((d + 1) % 3, (d + 2) % 3);
        let [nx, ny, _] = grid.face_counts(axis);
        for (f, &area) in cut.open_areas(axis).iter().enumerate() {
            let p = [f % nx, f / nx % ny, f / (nx * ny)];
            if area == 0. || p[d] == 0 || p[d] == n[d] {
                continue;
            }
            let face = &lines[d].faces[p[d]];
            let x = face.values;
            let (mut open, mut integral) = (0., 0.);
            for a in &lines[j].segments[p[j]] {
                for b in &lines[k].segments[p[k]] {
                    if face.arms & a.arms & b.arms != 0 {
                        continue;
                    }
                    let weight = a.width * b.width;
                    open += weight;
                    integral += weight * evaluate([d, j, k], x, a.values, b.values);
                }
            }
            if (open - area).abs() > 1e-11 * h[j] * h[k] {
                return Err(format!("bracket aperture mismatch at {axis:?} {p:?}").into());
            }
            fields[d][f] = scale * integral / area;
        }
    }
    Ok(fields)
}

pub(super) fn laplacian(cut: &CutCellGeometry, shift_cells: f64) -> Result<Fields> {
    averages(cut, shift_cells, moments, SCALE, |[_, j, k], x, y, z| {
        // The two transverse derivatives of the scalar Laplacian.
        let dy = x[2] * y[1] * z[0] + x[0] * (y[3] * z[0] + y[1] * z[2]);
        let dz = x[2] * y[0] * z[1] + x[0] * (y[2] * z[1] + y[0] * z[3]);
        dy * D[k] - dz * D[j]
    })
}

// Let L_i = P_i'/P_i. Since u = ψ (L × D) and u·∇ψ = 0,
// (u·∇)u = ψ² [diag(L') (L × D)] × D. Multiplying the factors
// through by P_i² cancels all denominators, even at a wall root.
pub(super) fn convection(cut: &CutCellGeometry, shift_cells: f64) -> Result<Fields> {
    averages(
        cut,
        shift_cells,
        products,
        SCALE * SCALE,
        |[i, j, k], x, y, z| {
            let dy = y[2] * (z[1] * x[0] * D[i] - x[1] * z[0] * D[k]);
            let dz = z[2] * (x[1] * y[0] * D[j] - y[1] * x[0] * D[i]);
            dy * D[k] - dz * D[j]
        },
    )
}

// The double root at a stationary wall leaves only the normal-normal
// Hessian entry of ψ. Thus the fluid traction is μ (Δψ) n × D.
pub(super) fn shear_pa(wall: &CutCellWall, shift_m: f64) -> [f64; 3] {
    let bracket = Bracket::new(shift_m);
    let c = wall.centroid_m;
    let hessian_n = std::array::from_fn(|d| {
        let a = wall.area_vector_m2[d];
        if a == 0. {
            return 0.;
        }
        let mut s = a.signum();
        for (i, roots) in bracket.walls().into_iter().enumerate() {
            // P = Q² and P''(r) = 2 Q'(r)² at a root r.
            let (mut q, mut derivative) = (1., 0.);
            for r in [0., 1.].iter().chain(roots) {
                derivative = derivative * (c[i] - r) + q;
                q *= c[i] - r;
            }
            let v = if i == d { derivative } else { q };
            s *= v * v;
        }
        2. * s
    });
    cross(hessian_n).map(|v| MU * SCALE * v)
}

// Extend the polynomial through the solid. The surface integral of
// μ∂ₙu is μ times the volume integral of Δu. On either rectangular arm,
// ∫P' = ∫P'' = 0 because both endpoints are double roots. Only ∫P'''
// along the differentiated axis survives.
pub(super) fn shear_force_n(shift_m: f64) -> [f64; 3] {
    let part = Bracket::new(shift_m);
    let [a, b, c] = part.x;
    let [p, q, r] = part.y;
    let mut total = [0.; 3];
    for bounds in [[[a, c], [p, q], part.z], [[a, b], [q, r], part.z]] {
        let integrals = [0, 1, 2].map(|d| {
            let [lo, hi] = bounds[d];
            moments(part.walls()[d], lo, hi).map(|v| (hi - lo) * v)
        });
        for d in 0..3 {
            total[d] += integrals[d][3] * integrals[(d + 1) % 3][0] * integrals[(d + 2) % 3][0];
        }
    }
    cross(total).map(|v| MU * SCALE * v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{fixture, flow};

    // Direct pointwise curl via the product rule. Extend the polynomial
    // through the solid for centred derivative stencils at the wall.
    fn velocity([x, y, z]: [f64; 3], shift: f64) -> [f64; 3] {
        let dx = [
            x,
            x - 1.,
            x - 0.21 - shift,
            x - 0.42 - shift,
            x - 0.79 - shift,
        ];
        let dy = [y, y - 1., y - 0.21, y - 0.42, y - 0.79];
        let dz = [z, z - 1., z - 0.28, z - 0.72];
        let factors = [&dx[..], &dy[..], &dz[..]];
        let value = factors.map(|f| f.iter().product::<f64>());
        let scale = 6.0e10 * value.iter().product::<f64>();
        let [a, b, c] = [0, 1, 2].map(|d| {
            let mut sum = 0.;
            for i in 0..factors[d].len() {
                sum += factors[d][..i]
                    .iter()
                    .chain(&factors[d][i + 1..])
                    .product::<f64>();
            }
            scale * sum * value[(d + 1) % 3] * value[(d + 2) % 3]
        });
        [b + 0.6 * c, 0.8 * c - a, -0.6 * a - 0.8 * b]
    }

    fn gauss([lo, hi]: [f64; 2]) -> impl Iterator<Item = (f64, f64)> {
        let half = (hi - lo) * 0.5;
        // Twelve nodes integrate products of velocity polynomials exactly.
        [
            (0.1252334085114689, 0.2491470458134028),
            (0.3678314989981802, 0.2334925365383548),
            (0.5873179542866175, 0.2031674267230659),
            (0.7699026741943047, 0.1600783285433462),
            (0.9041172563704749, 0.1069393259953184),
            (0.9815606342467192, 0.04717533638651183),
        ]
        .into_iter()
        .flat_map(move |(x, w)| [-x, x].map(|q| (lo + half * (1. + q), w * half)))
    }

    fn offset(mut x: [f64; 3], d: usize, h: f64, shift: f64) -> [f64; 3] {
        x[d] += h;
        velocity(x, shift)
    }

    #[test]
    fn convection_matches_direct_velocity_gradient_on_full_and_clipped_faces() -> Result<()> {
        let h = 1. / 32.;
        for cells in [-0.25, 0.5] {
            let owner = fixture(32, cells)?;
            let cut = owner.state().cut_cell_geometry().unwrap();
            let field = convection(cut, cells)?;
            let shift = cells * h;
            for (d, axis) in AXES.into_iter().enumerate() {
                // Full opening and a partially blocked rectangle at the
                // inside corner. Each transverse pair is in cyclic order.
                let right = [0.42 + shift, 14. * h];
                let full = [2. * h, 3. * h];
                for (p, a, b) in [
                    ([2, 2, 2], full, full),
                    [
                        ([18, 13, 17], [0.42, 14. * h], [17. * h, 18. * h]),
                        ([13, 18, 17], [17. * h, 18. * h], right),
                        ([13, 13, 17], right, [0.42, 14. * h]),
                    ][d],
                ] {
                    let f = cut.geometry().face_index(axis, p).unwrap();
                    let mut sum = 0.;
                    for (s, w) in gauss(a) {
                        for (t, v) in gauss(b) {
                            let mut x = p.map(|q| q as f64 * h);
                            x[(d + 1) % 3] = s;
                            x[(d + 2) % 3] = t;
                            let step = 1e-5;
                            for (i, u) in velocity(x, shift).into_iter().enumerate() {
                                let [l2, l, r, r2] =
                                    [-2., -1., 1., 2.].map(|q| offset(x, i, step * q, shift)[d]);
                                sum += w * v * u * (l2 - r2 + 8. * (r - l)) / (12. * step);
                            }
                        }
                    }
                    let area = (a[1] - a[0]) * (b[1] - b[0]);
                    assert!((area - cut.open_areas(axis)[f]).abs() < 1e-16);
                    let (got, want) = (field[d][f], sum / area);
                    assert!(want.abs() > 1e-23, "{axis:?} {p:?} {want:e}");
                    assert!(
                        (got - want).abs() < 1e-8 * want.abs(),
                        "{axis:?} {p:?} {got:e} vs {want:e}"
                    );
                }
            }
        }
        Ok(())
    }

    fn traction(x: [f64; 3], d: usize, sign: f64, shift: f64) -> [f64; 3] {
        let h = 1e-5;
        let [a, b, c, e] = [-2., -1., 1., 2.].map(|s| offset(x, d, h * s, shift));
        std::array::from_fn(|i| sign * MU * (a[i] - e[i] + 8. * (c[i] - b[i])) / (12. * h))
    }

    #[test]
    fn patch_shear_agrees_with_normal_difference_on_every_orientation() -> Result<()> {
        for cells in [-0.25, 0.28] {
            let owner = fixture(32, cells)?;
            let shift = cells / 32.;
            let mut seen = [[false; 2]; 3];
            for wall in owner.state().cut_cell_geometry().unwrap().walls() {
                let d = wall.area_vector_m2.iter().position(|&a| a != 0.).unwrap();
                let sign = wall.area_vector_m2[d].signum();
                let actual = shear_pa(wall, shift);
                let expected = traction(wall.centroid_m, d, sign, shift);
                assert_eq!(actual[d], 0.);
                for (s, t) in actual.into_iter().zip(expected) {
                    assert!((s - t).abs() < 1e-14, "{wall:?}, {s} vs {t}");
                    seen[d][usize::from(sign > 0.)] |= t.abs() > 1e-7;
                }
            }
            assert_eq!(seen, [[true; 2]; 3]);
        }
        Ok(())
    }

    #[test]
    fn integrated_force_matches_quadrature_over_six_sides_and_both_caps() {
        for shift in [-0.25 / 32., 0., 0.5 / 32.] {
            let [a, b, c] = [0.21, 0.42, 0.79].map(|q| q + shift);
            let z = [0.28, 0.72];
            let mut force = [0.; 3];
            for (d, sign, plane, s, t) in [
                (0, -1., a, [0.21, 0.79], z),
                (0, 1., b, [0.42, 0.79], z),
                (0, 1., c, [0.21, 0.42], z),
                (1, -1., 0.21, z, [a, c]),
                (1, 1., 0.42, z, [b, c]),
                (1, 1., 0.79, z, [a, b]),
                (2, -1., 0.28, [a, b], [0.21, 0.79]),
                (2, -1., 0.28, [b, c], [0.21, 0.42]),
                (2, 1., 0.72, [a, b], [0.21, 0.79]),
                (2, 1., 0.72, [b, c], [0.21, 0.42]),
            ] {
                for (u, w) in gauss(s) {
                    for (v, q) in gauss(t) {
                        let mut x = [plane, u, v];
                        x.rotate_right(d);
                        for (component, shear) in force.iter_mut().zip(traction(x, d, sign, shift))
                        {
                            *component += w * q * shear;
                        }
                    }
                }
            }
            for (got, want) in shear_force_n(shift).into_iter().zip(force) {
                assert!((got - want).abs() < 1e-16, "{got} vs {want}");
            }
        }
    }

    #[test]
    fn laplacian_matches_quadrature_of_velocity_differences_on_clipped_faces() -> Result<()> {
        let h = 1. / 32.;
        for cells in [-0.25, 0., 0.5] {
            let owner = fixture(32, cells)?;
            let cut = owner.state().cut_cell_geometry().unwrap();
            let field = laplacian(cut, cells)?;
            let target = flow::velocity(cut, cells)?;
            let shift = cells * h;
            let right = [0.42 + shift, 14. * h];
            for (d, p, rectangles) in [
                (
                    0,
                    [20, 13, 8],
                    vec![
                        [[0.42, 14. * h], [8. * h, 9. * h]],
                        [[13. * h, 0.42], [8. * h, 0.28]],
                    ],
                ),
                (1, [13, 20, 15], vec![[[15. * h, 16. * h], right]]),
                (2, [13, 13, 15], vec![[right, [0.42, 14. * h]]]),
                (2, [3, 3, 6], vec![[[3. * h, 4. * h], [3. * h, 4. * h]]]),
            ] {
                let index = cut.geometry().face_index(AXES[d], p).unwrap();
                let (mut sum, mut speed, mut area) = (0., 0., 0.);
                for [a, b] in rectangles {
                    for (s, w) in gauss(a) {
                        for (t, v) in gauss(b) {
                            let mut x = p.map(|i| i as f64 * h);
                            x[(d + 1) % 3] = s;
                            x[(d + 2) % 3] = t;
                            let step = 1e-4;
                            let centre = velocity(x, shift)[d];
                            speed += v * w * centre;
                            for i in 0..3 {
                                let [l2, l, r, r2] =
                                    [-2., -1., 1., 2.].map(|q| offset(x, i, step * q, shift)[d]);
                                sum += v * w * (-l2 + 16. * l - 30. * centre + 16. * r - r2)
                                    / (12. * step * step);
                            }
                            area += v * w;
                        }
                    }
                }
                assert!((area - cut.open_areas(AXES[d])[index]).abs() < 1e-16);
                assert!((speed / area - target[d][index]).abs() < 1e-15);
                let (got, want) = (field[d][index], sum / area);
                assert!((got - want).abs() < 2e-9, "{p:?}, {got} vs {want}");
            }
        }
        Ok(())
    }
}
