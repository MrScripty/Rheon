//! Exact pressure traction for a mixed term in the local Taylor series.
use super::{Pressures, SubfaceMethod, WallBlock};
use crate::{
    GridGeometry,
    voxel_material::{MaterialPair, MaterialProperties, VoxelMaterialState as State},
};

const H: [f64; 3] = [0.125, 0.25, 0.0625];
const RHO: f64 = 2.;
const DT: f64 = 1. / 32.;

fn manufactured(grid: GridGeometry, d: usize, gauge: f64) -> State {
    let fluid = MaterialProperties::new(RHO, 0.).unwrap();
    let phase = vec![1.; grid.cell_len()];
    let mut state = State::new_with_periodic_axes(
        grid,
        MaterialPair::new(fluid, fluid),
        &phase,
        [true; 3],
        1 << 20,
    )
    .unwrap();
    let [nx, ny, _] = state.grid.counts();
    for (i, p) in state.pressure.iter_mut().enumerate() {
        let q = [i % nx, i / nx % ny, i / (nx * ny)];
        let x = state.grid.cell_position(q).unwrap();
        let (a, b) = (x[(d + 1) % 3], x[(d + 2) % 3]);
        *p = gauge + a - 2. * b + x[d] * (3. * a + b);
    }
    state
}

#[test]
fn mixed_normal_and_tangent_pressure_gives_exact_acceleration_on_both_planes() {
    for d in 0..3 {
        let (a, b) = ((d + 1) % 3, (d + 2) % 3);
        let mut block = WallBlock {
            low: [0; 3],
            high: [8; 3],
        };
        block.low[d] = 2;
        block.high[d] = 6;
        let grid = GridGeometry::new([8; 3], H, [-0.5, -1., -0.25]).unwrap();
        let child = block.grid(&grid).unwrap();
        let coarse = manufactured(grid, d, 16.);
        let fine = manufactured(child, d, -7.);
        let pair = Pressures::new(&coarse, &coarse.pressure, &fine, block, DT);
        let mut planes = [0; 2];
        pair.visit(|tile| {
            // The manufactured polynomial is local. Skip stencils that
            // would cross its discontinuity on a transverse periodic seam.
            if [a, b]
                .into_iter()
                .any(|t| matches!(tile.exterior[t], 0 | 7))
            {
                return Ok(());
            }
            let sample = |method| pair.subfaces(&tile, &fine.velocity, method, [0.; 3]);
            let span = sample(SubfaceMethod::FullSpan)?;
            let half = sample(SubfaceMethod::Moment { zero_mean: true })?;
            let center = coarse.grid.cell_position(tile.exterior).unwrap();
            for (k, q) in tile.children.iter().enumerate() {
                let x = fine.grid.face_position(tile.axis, *q).unwrap();
                // With no initial speed, the residual is the requested
                // pressure change. Evaluate -dt/rho times the exact
                // normal derivative minus its tile average.
                let exact = -DT / RHO * (3. * (x[a] - center[a]) + x[b] - center[b]);
                assert!((span.residual[k] - exact).abs() < 1e-14);
                assert!((half.residual[k] - 3. * exact).abs() < 1e-14);
            }
            planes[usize::from(tile.signed_area > 0.)] += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(planes, [36; 2]);
    }
}
