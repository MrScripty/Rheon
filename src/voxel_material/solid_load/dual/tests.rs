use super::*;
use crate::{CollisionMesh, GridGeometry, MeshPolicy};

const H: [f64; 3] = [0.125, 0.25, 0.0625];
const EPS: f64 = 1. / 4096.;

// Shear a rectangular solid along X as Y increases. The analytic
// volume is independent of shear and of the clipping implementation.
fn obstacle(low: [f64; 3], high: [f64; 3], skew: f64) -> CutCellGeometry {
    let origin = [-0.25, 0.5, -0.125];
    let grid = GridGeometry::new([8; 3], H, origin).unwrap();
    let vertices = (0..8)
        .map(|i| {
            let mut p = std::array::from_fn(|d| {
                let k = if i & (1 << d) == 0 { low[d] } else { high[d] };
                origin[d] + k * H[d]
            });
            p[0] += if i & 2 == 0 { -skew } else { skew } * H[0];
            p
        })
        .collect();
    let shell = CollisionMesh::new(
        vertices,
        vec![
            [0, 4, 6],
            [0, 6, 2],
            [1, 3, 7],
            [1, 7, 5],
            [0, 1, 5],
            [0, 5, 4],
            [2, 6, 7],
            [2, 7, 3],
            [0, 2, 3],
            [0, 3, 1],
            [4, 5, 7],
            [4, 7, 6],
        ],
        MeshPolicy::ConvexSolid,
    )
    .unwrap();
    CutCellGeometry::from_convex_mesh(&grid, &shell, 4 << 20).unwrap()
}

// Independently integrate the pressure impulse over all active staggered
// masses for unit time. Exterior pressures use the adjacent cell value.
// Separately count each half volume whose endpoint cannot accelerate.
fn reaction(cut: &CutCellGeometry, p: &[f64], axis: Axis) -> (f64, f64) {
    let grid = cut.geometry();
    let d = axis.index();
    let wet = cut.fluid_volumes();
    let mut reaction = 0.;
    let mut blocked = 0.;
    for (i, &volume) in wet.iter().enumerate() {
        if volume == 0. {
            continue;
        }
        let q = coordinate(grid, i);
        for sign in [-1_isize, 1] {
            let mut face = q;
            face[d] += usize::from(sign > 0);
            let a = cut.open_areas(axis)[grid.face_index(axis, face).unwrap()];
            let neighbor = q[d].checked_add_signed(sign).and_then(|k| {
                let mut other = q;
                other[d] = k;
                grid.cell_index(other)
            });
            if let Some(j) = neighbor {
                if a == 0. {
                    blocked += 0.5 * volume;
                } else {
                    let gradient = sign as f64 * (p[j] - p[i]) / H[d];
                    reaction += 0.5 * volume * gradient;
                }
            } else {
                reaction -= sign as f64 * a * p[i];
            }
        }
    }
    (reaction, blocked)
}

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 2e-13, "{a:e} vs {b:e}");
}

fn pressures(cut: &CutCellGeometry, f: impl Fn(usize) -> f64) -> Vec<f64> {
    cut.fluid_volumes()
        .iter()
        .enumerate()
        .map(|(i, &v)| if v > 0. { f(i) } else { f64::NAN })
        .collect()
}

fn patch_force(cut: &CutCellGeometry, p: &[f64]) -> [f64; 3] {
    let mut base = [0.; 3];
    let mut per_cell = vec![[0.; 3]; p.len()];
    let mut transpose = vec![[0.; 3]; p.len()];
    for wall in cut.walls() {
        for (f, area) in base.iter_mut().zip(wall.area_vector_m2) {
            *f -= area * p[wall.cell];
        }
        weights(cut, wall, |d, lo, hi, weight| {
            assert!(lo == wall.cell || hi == wall.cell);
            assert!(weight.is_normal());
            per_cell[wall.cell][d] += weight * (p[hi] - p[lo]);
            transpose[lo][d] -= weight;
            transpose[hi][d] += weight;
            Ok(())
        })
        .unwrap();
    }
    for (i, value) in per_cell.iter().enumerate() {
        if p[i].is_nan() {
            assert_eq!(transpose[i], [0.; 3]);
            continue;
        }
        let direct = correction(cut, p, i).unwrap();
        for (&a, b) in value.iter().zip(direct) {
            close(a, b);
        }
    }
    std::array::from_fn(|d| {
        let delta = per_cell.iter().map(|v| v[d]).sum::<f64>();
        let scatter = transpose
            .iter()
            .zip(p)
            .filter(|(_, v)| v.is_finite())
            .map(|(w, v)| w[d] * v)
            .sum::<f64>();
        close(delta, scatter);
        base[d] + delta
    })
}

#[test]
fn patch_differences_recover_the_applied_force_and_blocked_half_mass() {
    for (low, high, skew) in [
        ([1.; 3], [7.; 3], 0.),
        ([1., 2.25, 2.5], [6.75, 5.75, 5.5], 0.),
        ([2. + EPS; 3], [6. - EPS; 3], 0.),
        ([3. - EPS; 3], [5. + EPS; 3], 0.),
        ([2.125; 3], [5.875; 3], 0.375),
    ] {
        let cut = obstacle(low, high, skew);
        let grid = cut.geometry();
        let volume = (0..3).map(|d| (high[d] - low[d]) * H[d]).product::<f64>();
        let gradient = [3., -2., 0.5];
        let affine = pressures(&cut, |i| {
            let x = grid.cell_position(coordinate(grid, i)).unwrap();
            4. + x.into_iter().zip(gradient).map(|(a, b)| a * b).sum::<f64>()
        });
        let arbitrary = pressures(&cut, |i| (0.731 * i as f64).sin() + 0.1 * (i % 7) as f64);
        let linear = patch_force(&cut, &affine);
        let general = patch_force(&cut, &arbitrary);
        for axis in Axis::ALL {
            let d = axis.index();
            let (direct, blocked) = reaction(&cut, &affine, axis);
            assert!(blocked > 0.);
            close(linear[d], direct);
            close(linear[d], -gradient[d] * (volume + blocked));
            close(general[d], reaction(&cut, &arbitrary, axis).0);
        }
    }
}

#[test]
fn partial_aperture_on_full_exterior_cell_contributes_once() {
    let cut = obstacle([1., 2.25, 2.5], [6.75, 5.75, 5.5], 0.);
    let grid = cut.geometry();
    let low = grid.cell_index([0, 2, 3]).unwrap();
    let high = grid.cell_index([1, 2, 3]).unwrap();
    assert_eq!(cut.fluid_volumes()[low], grid.cell_volume());
    // The high face is 3/4 blocked. Only its open link contributes.
    let mut sum = 0.;
    for wall in cut.walls().iter().filter(|w| w.cell == low) {
        weights(&cut, wall, |d, a, b, w| {
            assert_eq!((d, a, b), (0, low, high));
            sum += w;
            Ok(())
        })
        .unwrap();
    }
    close(sum, 0.375 * H[1] * H[2]);
}

#[test]
fn visitor_failure_stops_the_stencil_immediately() {
    let cut = obstacle([2.125; 3], [5.875; 3], 0.375);
    let mut calls = 0;
    let result = cut.walls().iter().try_for_each(|wall| {
        weights(&cut, wall, |_, _, _, _| {
            calls += 1;
            Err(Error::Cancelled)
        })
    });
    assert_eq!(result, Err(Error::Cancelled));
    assert_eq!(calls, 1);
}
