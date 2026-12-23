use super::*;
use crate::solid_mask::OccupiedSolid;
use crate::voxel_material::{Inflow, MaterialPair, OpenFace, coordinate};
use crate::{CollisionMesh, CutCellGeometry, GridGeometry, MeshPolicy};

const H: [f64; 3] = [0.125, 0.25, 0.0625];
const LIMIT: usize = 4 << 20;

// Distances to each outer wall in grid cells. Opposite X shifts on the
// two Y planes shear the box while preserving its volume.
fn obstacle(gap: f64, skew: f64) -> VoxelMaterialState {
    let origin = [-0.25, 0.5, -0.125];
    let grid = GridGeometry::new([8; 3], H, origin).unwrap();
    let vertices = (0..8)
        .map(|i| {
            let mut p = std::array::from_fn(|d| {
                let q = if i & (1 << d) == 0 { gap } else { 8. - gap };
                origin[d] + q * H[d]
            });
            p[0] += if i & 2 == 0 { -skew } else { skew } * H[0];
            p
        })
        .collect();
    let mesh = CollisionMesh::new(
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
    let cut = CutCellGeometry::from_convex_mesh(&grid, &mesh, LIMIT).unwrap();
    let mut state = VoxelMaterialState::new_with_solid(
        grid.clone(),
        MaterialPair::water_air(),
        &vec![1.; grid.cell_len()],
        [false; 3],
        Some(OccupiedSolid::Cut(cut)),
        LIMIT,
    )
    .unwrap();
    let inflow = Inflow {
        liquid_fraction: 1.,
        temperature_kelvin: 300.,
    };
    state.open.0[0] = [
        Some(OpenFace::VelocityInlet {
            speed_m_s: 0.1,
            inflow,
        }),
        Some(OpenFace::Pressure {
            pressure_pa: 17.,
            inflow,
        }),
    ];
    state.open.validate([false; 3]).unwrap();
    state
}

#[test]
fn transpose_recovers_signed_one_sided_weights_and_one_cell_open_gaps() {
    // For a single complete wall footprint the tangential moments cancel.
    // The normal extrapolation uses only the near and outward samples.
    // With a single cell to an opening neither sample beyond it exists.
    for (gap, near, inward_weight) in [(1., 0, 1.), (2., 1, 1.5), (2.25, 2, 0.75)] {
        let state = obstacle(gap, 0.);
        let grid = state.geometry();
        let mut weights = vec![f64::NAN; grid.cell_len()];
        for axis in Axis::ALL {
            let d = axis.index();
            let area = H[(d + 1) % 3] * H[(d + 2) % 3];
            for high in [false, true] {
                let signed = if high { -area } else { area };
                let mut p = [3; 3];
                p[d] = if high { 7 - near } else { near };
                let cell = grid.cell_index(p).unwrap();
                cut_pressure_transpose(&state, axis, |wall| wall.cell == cell, &mut weights)
                    .unwrap();
                let mut expected = vec![0.; grid.cell_len()];
                expected[cell] = signed * inward_weight;
                if near > 0 {
                    p[d] = if high { p[d] + 1 } else { p[d] - 1 };
                    expected[grid.cell_index(p).unwrap()] = signed * (1. - inward_weight);
                }
                for (actual, exact) in weights.iter().zip(expected) {
                    assert!(
                        (actual - exact).abs() < 1e-13 * area,
                        "gap={gap} {axis:?} high={high} actual={actual} exact={exact}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_triangular_patch_scatters_centered_tangential_moments_with_opposite_signs() {
    let state = obstacle(2., 0.);
    let grid = state.geometry();
    let index = |p| grid.cell_index(p).unwrap();
    let cell = index([1, 3, 3]);
    let center = grid.cell_position([1, 3, 3]).unwrap();
    // On the upstream face the diagonal runs from low Y,Z to high
    // Y,Z. The upper triangle's offsets are -hy/6 and +hz/6.
    let triangle = state
        .cut_cell_geometry()
        .unwrap()
        .walls()
        .iter()
        .find(|wall| wall.cell == cell && wall.centroid_m[2] > center[2])
        .unwrap();
    let mut weights = vec![0.; grid.cell_len()];
    cut_pressure_transpose(
        &state,
        Axis::X,
        |wall| std::ptr::eq(wall, triangle),
        &mut weights,
    )
    .unwrap();
    let area = H[1] * H[2] / 2.;
    let mut exact = vec![0.; grid.cell_len()];
    exact[cell] = 1.5 * area;
    exact[index([0, 3, 3])] = -0.5 * area;
    exact[index([1, 2, 3])] = area / 12.;
    exact[index([1, 4, 3])] = -area / 12.;
    exact[index([1, 3, 2])] = -area / 12.;
    exact[index([1, 3, 4])] = area / 12.;
    for (w, target) in weights.iter().zip(exact) {
        assert!((w - target).abs() < 1e-13 * area);
    }
}

#[test]
fn inclined_wall_scatter_matches_direct_patch_forces_and_volume_integral() {
    let mut state = obstacle(2.125, 0.375);
    let grid = state.geometry().clone();
    let cut = state.cut_cell_geometry().unwrap().clone();
    let mut weights = vec![0.; grid.cell_len()];
    let gradient = [3., -2., 0.5];
    let volume = (8_f64 - 2. * 2.125).powi(3) * grid.cell_volume();
    for affine in [false, true] {
        for (i, p) in state.pressure.iter_mut().enumerate() {
            let x = grid.cell_position(coordinate(&grid, i)).unwrap();
            *p = if affine {
                4. + x.into_iter().zip(gradient).map(|(v, g)| v * g).sum::<f64>()
            } else {
                (0.731 * i as f64).sin() + 0.1 * (i % 7) as f64
            };
        }
        let direct = solid_load(&state, ForceTorque::default())
            .unwrap()
            .unwrap()
            .pressure;
        for axis in Axis::ALL {
            let d = axis.index();
            for all in [false, true] {
                let mut patch = 0;
                cut_pressure_transpose(
                    &state,
                    axis,
                    |_| {
                        patch += 1;
                        all || patch % 3 == 1
                    },
                    &mut weights,
                )
                .unwrap();
                assert_eq!(patch, cut.walls().len());
                let force: f64 = weights
                    .iter()
                    .zip(&state.pressure)
                    .map(|(w, p)| w * p)
                    .sum();
                let expected = if all {
                    direct.force_n[d]
                } else {
                    cut.walls()
                        .iter()
                        .step_by(3)
                        .map(|wall| {
                            -wall.area_vector_m2[d] * cut_pressure(&state, &cut, wall).unwrap().0
                        })
                        .sum()
                };
                assert!((force - expected).abs() < 1e-12);
                assert!(
                    weights
                        .iter()
                        .zip(cut.fluid_volumes())
                        .all(|(&w, &v)| v > 0. || w == 0.)
                );
                if all {
                    assert!(weights.iter().sum::<f64>().abs() < 1e-13);
                    if affine {
                        // Integral of -p n on a closed solid is -V grad p.
                        assert!((force + volume * gradient[d]).abs() < 1e-12);
                    }
                }
            }
        }
    }
}

#[test]
fn empty_selection_clears_stale_weights_and_short_buffers_are_rejected() {
    let state = obstacle(2., 0.);
    let mut weights = vec![1.; state.geometry().cell_len()];
    cut_pressure_transpose(&state, Axis::X, |_| false, &mut weights).unwrap();
    assert!(weights.iter().all(|&w| w == 0.));
    assert_eq!(
        cut_pressure_transpose(&state, Axis::X, |_| true, &mut weights[1..]),
        Err(VoxelMaterialError::GeometryMismatch)
    );
}
