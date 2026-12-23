//! Sparse six-link wall corrections for the sealed, axis-aligned bracket.
//! Stencils that share faces add to one small column matrix before inversion.
use super::{AXES, Fields, Result, metric::Rule};
use rheon::{CutCellGeometry, CutCellWall};
use std::array;

const K: usize = 6;

/// One fragment of a wall in a column. Its interval starts at `lo`
/// in increasing coordinate order, independent of normal direction.
struct Patch {
    axis: usize,
    line: usize,
    lo: usize,
    reverse: bool,
    width: f64,
    fraction: f64,
}

impl Patch {
    fn new(cut: &CutCellGeometry, wall: &CutCellWall) -> Result<Self> {
        let grid = cut.geometry();
        let [nx, ny, _] = grid.counts();
        let mut cell = [wall.cell % nx, wall.cell / nx % ny, wall.cell / (nx * ny)];
        let mut axes = (0..3).filter(|&d| wall.area_vector_m2[d] != 0.);
        let axis = axes.next().ok_or("empty wall normal")?;
        if axes.next().is_some() {
            return Err("wet projection requires axis-aligned walls".into());
        }
        let h = grid.spacing()[axis];
        let area = wall.area_vector_m2[axis];
        let reverse = area < 0.;
        // A plane exactly on a face belongs to the adjacent wet cell.
        // The first open face is always the far side of that cell.
        let first = cell[axis] + usize::from(!reverse);
        let lo = first
            .checked_sub(if reverse { K - 1 } else { 0 })
            .ok_or("wall stencil leaves the domain")?;
        if lo == 0 || lo + K > grid.counts()[axis] {
            return Err(format!(
                "six-link stencil reaches a sealed end at cell {}",
                wall.cell
            )
            .into());
        }
        let position = (wall.centroid_m[axis] - grid.origin()[axis]) / h;
        let width = area.signum() * (first as f64 - position);
        let fraction = area.abs() / (h * h);
        if !(width > 0. && width <= 1. + 1e-11 && fraction > 0. && fraction <= 1. + 1e-11) {
            return Err(format!("invalid wall fragment at cell {}", wall.cell).into());
        }
        cell[axis] = 0;
        let line = grid
            .face_index(AXES[axis], cell)
            .ok_or("invalid wall column")?;
        Ok(Self {
            axis,
            line,
            lo,
            reverse,
            width: width.min(1.),
            fraction,
        })
    }
}

fn weights(w: f64) -> [f64; K] {
    // Orthogonal polynomials on i=0..5: 1, z=i-5/2, z²-35/12.
    // Squared norms 6, 35/2, 112/3 give the minimum-norm weights
    // for evaluation at the wall i=-w without a Vandermonde solve.
    let wall = -w - 2.5;
    array::from_fn(|i| {
        let z = i as f64 - 2.5;
        1. / 6. + wall * z / 17.5 + (wall * wall - 35. / 12.) * (z * z - 35. / 12.) * (3. / 112.)
    })
}

fn force_weights(w: f64, force: bool) -> [f64; K] {
    let deficit = w - 0.5;
    let slope = if force {
        (-0.5 * w * w - 2.5 * deficit) / 17.5
    } else {
        0.
    };
    array::from_fn(|i| deficit / 6. + slope * (i as f64 - 2.5))
}

fn balanced_weights(w: f64) -> [f64; K] {
    // In the centred basis above, b represents the linear functional
    // D p(0) + E p'(0) on cubics in x=w+i. The fourth basis function
    // z(z²-101/20) is orthogonal to the first three with norm²=324/5.
    // Staying in their span selects the minimum Euclidean norm solution.
    let t = -w - 2.5;
    let d = w - 0.5;
    let e = w * (w - 1.) / 2.;
    let linear = (d * t + e) / 17.5;
    let quadratic = (d * (t * t - 35. / 12.) + 2. * e * t) * (3. / 112.);
    let cubic = (d * t * (t * t - 101. / 20.) + e * (3. * t * t - 101. / 20.)) * (5. / 324.);
    array::from_fn(|i| {
        let z = i as f64 - 2.5;
        d / 6. + linear * z + quadratic * (z * z - 35. / 12.) + cubic * z * (z * z - 101. / 20.)
    })
}

fn stencil(w: f64, rule: Rule) -> Result<([f64; K], [[f64; K]; K])> {
    match rule {
        Rule::Spread | Rule::Force => {
            let g = force_weights(w, rule == Rule::Force);
            Ok((weights(w), g.map(|v| [v; K])))
        }
        Rule::Balanced => {
            // Project diag(b) onto constant and linear rows so transpose
            // application preserves each link's affine pressure response.
            let projection = array::from_fn(|i| {
                array::from_fn(|j| 1. / 6. + (i as f64 - 2.5) * (j as f64 - 2.5) / 17.5)
            });
            Ok((balanced_weights(w), projection))
        }
        _ => Err("expected a coupled wall rule".into()),
    }
}

fn identity(n: usize) -> Vec<f64> {
    let mut a = vec![0.; n * n];
    for v in a.iter_mut().step_by(n + 1) {
        *v = 1.;
    }
    a
}

fn invert(matrix: &[f64], n: usize) -> Result<Vec<f64>> {
    let mut a = matrix.to_vec();
    let mut inverse = identity(n);
    for j in 0..n {
        let mut pivot = j;
        for i in j + 1..n {
            if a[i * n + j].abs() > a[pivot * n + j].abs() {
                pivot = i;
            }
        }
        let scale = a[pivot * n + j];
        if !scale.is_finite() || scale.abs() < 1e-12 {
            return Err("singular wet velocity transform".into());
        }
        for k in 0..n {
            a.swap(pivot * n + k, j * n + k);
            inverse.swap(pivot * n + k, j * n + k);
            a[j * n + k] /= scale;
            inverse[j * n + k] /= scale;
        }
        for i in 0..n {
            if i == j {
                continue;
            }
            let multiple = a[i * n + j];
            for k in 0..n {
                a[i * n + k] -= multiple * a[j * n + k];
                inverse[i * n + k] -= multiple * inverse[j * n + k];
            }
        }
    }
    Ok(inverse)
}

/// For B = sqrt(A) T invsqrt(M), bound BBᵀ and its inverse by
/// absolute row sums. All three quantities use aperture fractions.
fn spectral_bounds(area: &[f64], t: &[f64], inv: &[f64]) -> Result<(f64, f64)> {
    let n = area.len();
    let mut mass = vec![0.; n];
    for (row, a) in t.chunks_exact(n).zip(area) {
        for (m, b) in mass.iter_mut().zip(row) {
            *m += a * b;
        }
    }
    if mass.iter().any(|m| !m.is_finite() || *m <= 0.) {
        return Err("non-positive wall mass".into());
    }
    let mut upper = 0_f64;
    let mut inverse_upper = 0_f64;
    for i in 0..n {
        let mut row = 0.;
        let mut back = 0.;
        for j in 0..n {
            let root = (area[i] * area[j]).sqrt();
            let mut a = 0.;
            let mut b = 0.;
            for k in 0..n {
                a += t[i * n + k] * t[j * n + k] / mass[k];
                b += inv[k * n + i] * inv[k * n + j] * mass[k];
            }
            row += a.abs() * root;
            back += b.abs() / root;
        }
        if !row.is_finite() || !back.is_finite() {
            return Err("non-finite wet pressure response".into());
        }
        upper = upper.max(row);
        inverse_upper = inverse_upper.max(back);
    }
    Ok(((1. - 1e-10) / inverse_upper, (1. + 1e-10) * upper))
}

struct Block {
    start: usize,
    stride: usize,
    len: usize,
    transform: Vec<f64>,
    inverse: Vec<f64>,
}

impl Block {
    fn new(
        cut: &CutCellGeometry,
        patches: &[Patch],
        len: usize,
        rule: Rule,
    ) -> Result<(Self, (f64, f64))> {
        let grid = cut.geometry();
        let first = &patches[0];
        let d = first.axis;
        let stride = grid.counts()[..d].iter().product::<usize>();
        let start = first.line + first.lo * stride;
        let h = grid.spacing()[d];
        let open = cut.open_areas(AXES[d]);
        let area: Vec<_> = (0..len)
            .map(|i| open[start + i * stride] / (h * h))
            .collect();
        if area
            .iter()
            .any(|a| !a.is_finite() || *a <= 0. || *a > 1. + 1e-11)
        {
            return Err("wall stencil reaches a closed or invalid aperture".into());
        }
        let mut transform = identity(len);
        for patch in patches {
            let (c, g) = stencil(patch.width, rule)?;
            let index = |i| patch.lo - first.lo + if patch.reverse { K - 1 - i } else { i };
            for (i, gi) in g.iter().enumerate() {
                let row = index(i);
                if patch.fraction > area[row] + 1e-11 {
                    return Err("wall fragment exceeds its open aperture".into());
                }
                for (j, cj) in c.iter().enumerate() {
                    let scale = patch.fraction * gi[j] / area[row];
                    transform[row * len + index(j)] += scale * cj;
                }
            }
        }
        let inverse = invert(&transform, len)?;
        let bounds = spectral_bounds(&area, &transform, &inverse)?;
        Ok((
            Self {
                start,
                stride,
                len,
                transform,
                inverse,
            },
            bounds,
        ))
    }
}

pub(super) struct Wall {
    blocks: [Vec<Block>; 3],
    longest: usize,
    bounds: (f64, f64),
}

impl Wall {
    pub(super) fn new(cut: &CutCellGeometry, rule: Rule) -> Result<Self> {
        let h = cut.geometry().spacing();
        if h != [h[0]; 3] {
            return Err("wet projection requires cubic cells".into());
        }
        let mut patches = cut
            .walls()
            .iter()
            .map(|wall| Patch::new(cut, wall))
            .collect::<Result<Vec<_>>>()?;
        patches.sort_unstable_by_key(|p| (p.axis, p.line, p.lo));
        let mut wall = Self {
            blocks: array::from_fn(|_| Vec::new()),
            longest: 0,
            bounds: (1., 1.),
        };
        let mut pending = patches.as_slice();
        while let Some(first) = pending.first() {
            let mut end = first.lo + K;
            let mut count = 1;
            for next in &pending[1..] {
                if next.axis != first.axis || next.line != first.line || next.lo >= end {
                    break;
                }
                end = next.lo + K;
                count += 1;
            }
            let (block, (lower, upper)) = Block::new(cut, &pending[..count], end - first.lo, rule)?;
            wall.longest = wall.longest.max(block.len);
            wall.bounds.0 = wall.bounds.0.min(lower);
            wall.bounds.1 = wall.bounds.1.max(upper);
            wall.blocks[first.axis].push(block);
            pending = &pending[count..];
        }
        Ok(wall)
    }

    pub(super) fn bounds(&self) -> (f64, f64) {
        self.bounds
    }

    pub(super) fn forward(&self, fields: &mut Fields) {
        self.apply::<false, false>(fields);
    }

    pub(super) fn inverse(&self, fields: &mut Fields) {
        self.apply::<true, false>(fields);
    }

    pub(super) fn transpose(&self, fields: &mut Fields) {
        self.apply::<false, true>(fields);
    }

    fn apply<const INVERSE: bool, const TRANSPOSE: bool>(&self, fields: &mut Fields) {
        let mut scratch = vec![0.; self.longest];
        for (blocks, field) in self.blocks.iter().zip(fields) {
            for block in blocks {
                let matrix = if INVERSE {
                    &block.inverse
                } else {
                    &block.transform
                };
                let out = &mut scratch[..block.len];
                out.fill(0.);
                for (i, row) in matrix.chunks_exact(block.len).enumerate() {
                    if TRANSPOSE {
                        let x = field[block.start + i * block.stride];
                        for (v, a) in out.iter_mut().zip(row) {
                            *v += a * x;
                        }
                    } else {
                        out[i] = row
                            .iter()
                            .enumerate()
                            .map(|(j, a)| a * field[block.start + j * block.stride])
                            .sum();
                    }
                }
                for (i, &v) in out.iter().enumerate() {
                    field[block.start + i * block.stride] = v;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::fixture;
    use super::*;

    #[test]
    fn minimum_norm_moments_include_the_half_wet_end() {
        for w in [0.01, 0.125, 0.5, 0.875, 1.] {
            let c = weights(w);
            let g = force_weights(w, true);
            for degree in 0..=2 {
                let moment: f64 = c
                    .iter()
                    .enumerate()
                    .map(|(i, v)| v * (w + i as f64).powi(degree))
                    .sum();
                let expected = if degree == 0 { 1. } else { 0. };
                assert!((moment - expected).abs() < 3e-14);
            }
            let first: f64 = g.iter().enumerate().map(|(i, v)| i as f64 * v).sum();
            assert!((first + w * w / 2.).abs() < 2e-15);
            assert!((g.iter().sum::<f64>() - (w - 0.5)).abs() < 1e-15);
            // Null spaces are spanned by third and second differences.
            for t in c.windows(4) {
                assert!((t[0] - 3. * t[1] + 3. * t[2] - t[3]).abs() < 2e-15);
            }
            for t in g.windows(3) {
                assert!((t[0] - 2. * t[1] + t[2]).abs() < 1e-15);
            }
        }
    }

    #[test]
    fn balanced_preserves_quadratic_normal_flow_and_affine_pressure_jumps() -> Result<()> {
        let owner = fixture(32, 0.)?;
        let cut = owner.state().cut_cell_geometry().unwrap();
        for w in [0.01, 0.125, 0.5, 0.875, 1.] {
            let patch = Patch {
                axis: 0,
                line: 0,
                lo: 1,
                reverse: false,
                width: w,
                fraction: 1.,
            };
            let (block, _) = Block::new(cut, &[patch], K, Rule::Balanced)?;
            // Recover the actual mass correction from a column sum of T.
            let t = &block.transform;
            let x: [f64; K] = array::from_fn(|i| w + i as f64);
            let b: [f64; K] = array::from_fn(|j| (0..K).map(|i| t[i * K + j]).sum::<f64>() - 1.);
            for (degree, expected) in [w - 0.5, w * (w - 1.) / 2., 0., 0.].into_iter().enumerate() {
                let moment: f64 = b
                    .iter()
                    .zip(x)
                    .map(|(v, xi)| v * xi.powi(degree as i32))
                    .sum();
                assert!(
                    (moment - expected).abs() < 3e-13,
                    "width {w}, degree {degree}"
                );
            }
            // Fourth differences span the null space of all four moments.
            for q in b.windows(5) {
                assert!((q[0] - 4. * q[1] + 6. * q[2] - 4. * q[3] + q[4]).abs() < 1e-14);
            }
            let g = force_weights(w, true);
            for i in 0..K {
                let row = &t[i * K..(i + 1) * K];
                let velocity: f64 = row.iter().zip(x).map(|(v, xi)| v * xi * xi).sum();
                let pressure: f64 = (0..K).map(|j| t[j * K + i] * x[j]).sum();
                assert!((velocity - x[i] * x[i]).abs() < 3e-14);
                assert!((pressure - (1. + b[i]) * x[i]).abs() < 1e-14);
                assert!((row.iter().sum::<f64>() - 1. - g[i]).abs() < 2e-15);
                assert!(1. + b[i] > 0.);
            }
        }
        Ok(())
    }

    #[test]
    fn split_footprint_uses_patch_area_divided_by_open_area() -> Result<()> {
        let owner = fixture(32, 0.)?;
        let cut = owner.state().cut_cell_geometry().unwrap();
        let mut v = AXES.map(|a| vec![1.; cut.geometry().face_len(a)]);
        Wall::new(cut, Rule::Spread)?.forward(&mut v);
        // y=13 straddles the arm transition at 13.44. z=8 has only
        // 4% solid depth. The shorter arm discharges through faces
        // partly blocked by the longer one.
        for x in 0..=32 {
            let face = cut.geometry().face_index(AXES[0], [x, 13, 8]).unwrap();
            let expected = 1.
                + match x {
                    1..=6 => 0.04 * (0.72 - 0.5) / 6.,
                    14..=19 => 0.04 * 0.56 * (0.56 - 0.5) / (6. * (1. - 0.04 * 0.44)),
                    26..=31 => 0.04 * 0.44 * (0.72 - 0.5) / 6.,
                    _ => 0.,
                };
            assert!((v[0][face] - expected).abs() < 2e-14, "X face {x}");
        }
        Ok(())
    }

    #[test]
    fn fields_round_trip_and_pair_with_pressure_on_each_axis() -> Result<()> {
        let owner = fixture(32, 0.)?;
        let cut = owner.state().cut_cell_geometry().unwrap();
        let fields = |phase: f64| {
            AXES.map(|a| {
                (0..cut.geometry().face_len(a))
                    .map(|i| (phase * i as f64).sin())
                    .collect::<Vec<_>>()
            })
        };
        let v = fields(0.7);
        let p = fields(1.1);
        for rule in [Rule::Spread, Rule::Force, Rule::Balanced] {
            let wall = Wall::new(cut, rule)?;
            let mut u = v.clone();
            let mut q = p.clone();
            wall.forward(&mut u);
            wall.transpose(&mut q);
            for (d, axis) in AXES.into_iter().enumerate() {
                let mut work = 0.;
                for (i, &a) in cut.open_areas(axis).iter().enumerate() {
                    work += u[d][i] * p[d][i] - v[d][i] * q[d][i];
                    if a == 0. || matches!((i / [1, 32, 1024][d]) % 33, 0 | 32) {
                        assert_eq!(v[d][i], u[d][i]);
                        assert_eq!(p[d][i], q[d][i]);
                    }
                }
                assert!(work.abs() < 2e-12);
            }
            wall.inverse(&mut u);
            for (actual, original) in u.iter().flatten().zip(v.iter().flatten()) {
                assert!((actual - original).abs() < 2e-14);
            }
        }
        Ok(())
    }

    #[test]
    fn volume_and_quadratic_force_include_prescribed_outer_halves() -> Result<()> {
        let owner = fixture(32, 0.)?;
        let cut = owner.state().cut_cell_geometry().unwrap();
        let h = 1. / 32.;
        let solid = cut.solid_volume_m3();
        for rule in [Rule::Spread, Rule::Force, Rule::Balanced] {
            let wall = Wall::new(cut, rule)?;
            let (lower, upper) = wall.bounds();
            assert!(lower > 0. && lower <= 1. && upper >= 1.);
            let mut mass = AXES.map(|a| cut.open_areas(a).to_vec());
            let mut moment = mass.clone();
            for (d, stride) in [1, 32, 1024].into_iter().enumerate() {
                for (i, v) in moment[d].iter_mut().enumerate() {
                    *v *= ((i / stride) % 33) as f64 * h;
                }
            }
            wall.transpose(&mut mass);
            wall.transpose(&mut moment);
            for d in 0..3 {
                // Both boundary faces are present with full weights here.
                let volume = h * mass[d].iter().sum::<f64>() - h;
                assert!((volume + solid - 1.).abs() < 1e-12);
                if rule != Rule::Spread {
                    let integral = h * moment[d].iter().sum::<f64>() - h / 2.;
                    assert!((integral + solid * cut.solid_centroid_m()[d] - 0.5).abs() < 1e-12);
                }
                if rule == Rule::Balanced {
                    for (i, (&m, &mx)) in mass[d].iter().zip(&moment[d]).enumerate() {
                        let x = ((i / [1, 32, 1024][d]) % 33) as f64 * h;
                        assert!((mx - m * x).abs() < 1e-16);
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn overlapping_fragments_add_before_inverting_the_block() -> Result<()> {
        let owner = fixture(32, 0.)?;
        let cut = owner.state().cut_cell_geometry().unwrap();
        // Two six-point stencils overlap on four faces of a clear line.
        let patch = |lo| Patch {
            axis: 0,
            line: 0,
            lo,
            reverse: false,
            width: 1.,
            fraction: 0.25,
        };
        let (block, _) = Block::new(cut, &[patch(1), patch(3)], 8, Rule::Spread)?;
        let wall = Wall {
            blocks: [vec![block], vec![], vec![]],
            longest: 8,
            bounds: (1., 1.),
        };
        let mut v = [vec![1.; 9], vec![], vec![]];
        wall.forward(&mut v);
        for (i, &x) in v[0].iter().enumerate() {
            let count = match i {
                0 => 0.,
                3..=6 => 2.,
                _ => 1.,
            };
            assert!((x - 1. - count / 48.).abs() < 1e-15);
        }
        wall.inverse(&mut v);
        assert!(v[0].iter().all(|x| (x - 1.).abs() < 1e-14));
        Ok(())
    }

    #[test]
    fn short_clearance_rejected() -> Result<()> {
        // Build below the example's command-line minimum to exercise
        // the geometry check in Wall itself.
        let owner = super::super::pressure_fixture::fixture(16, 0.)?;
        let cut = owner.state().cut_cell_geometry().unwrap();
        assert!(Wall::new(cut, Rule::Force).is_err());
        Ok(())
    }
}
