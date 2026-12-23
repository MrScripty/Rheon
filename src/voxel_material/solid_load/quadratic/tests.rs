use super::*;
use crate::{CollisionMesh, GridGeometry, MeshPolicy};

const H: [f64; 3] = [0.125, 0.25, 0.0625];
const ORIGIN: [f64; 3] = [-0.5, 0.25, -0.75];

fn world(q: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| ORIGIN[i] + H[i] * q[i])
}

// In lattice coordinates the solid has x,y,z >= gap and x+y+z <= 3*gap+5.
fn tetrahedron(gap: f64) -> CutCellGeometry {
    let grid = GridGeometry::new([10; 3], H, ORIGIN).unwrap();
    let mut vertices = vec![world([gap; 3])];
    for d in 0..3 {
        let mut point = [gap; 3];
        point[d] += 5.;
        vertices.push(world(point));
    }
    let mesh = CollisionMesh::new(
        vertices,
        vec![[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]],
        MeshPolicy::ConvexSolid,
    )
    .unwrap();
    CutCellGeometry::from_convex_mesh(&grid, &mesh, 4 << 20).unwrap()
}

fn patch(cut: &CutCellGeometry, p: Cell) -> &CutCellWall {
    let i = cut.geometry().cell_index(p).unwrap();
    let mut walls = cut.walls().iter().filter(|w| w.cell == i);
    let wall = walls.next().unwrap();
    assert!(walls.next().is_none());
    wall
}

fn quadratic([x, y, z]: [f64; 3]) -> f64 {
    4. + 3. * x - 6. * y + 2. * z + 5. * x * x - y * y + 3. * z * z + 7. * x * y - 4. * x * z
        + 8. * y * z
}

fn samples(cut: &CutCellGeometry) -> Vec<f64> {
    let grid = cut.geometry();
    (0..grid.cell_len())
        .map(|i| {
            if cut.fluid_volumes()[i] == 0. {
                return f64::NAN;
            }
            quadratic(grid.cell_position(coordinate(grid, i)).unwrap())
        })
        .collect()
}

#[test]
fn inclined_triangle_matches_exact_edge_midpoint_cubature() {
    let cut = tetrahedron(3.75);
    let wall = patch(&cut, [6, 5, 5]);
    // The plane x+y+z=16.25 cuts a triangle with three intercepts
    // 0.25 cell widths from (6,5,5). The three edge midpoints with
    // equal weights integrate every polynomial through degree two.
    let expected = [[6.125, 5.125, 5.], [6.125, 5., 5.125], [6., 5.125, 5.125]]
        .map(world)
        .map(quadratic)
        .iter()
        .sum::<f64>()
        / 3.;
    assert!((quadratic(wall.centroid_m) - expected).abs() > 1e-6);
    let result = mean(&cut, wall, &samples(&cut)).unwrap().unwrap();
    assert!((result - expected).abs() < 2e-13, "{result} vs {expected}");
}

#[test]
fn offset_squares_integrate_curvature_and_exclude_a_blocked_wet_neighbor() {
    for (gap, p) in [(3., [2, 4, 4]), (3.75, [3, 5, 5])] {
        let cut = tetrahedron(gap);
        let wall = patch(&cut, p);
        let mut pressure = samples(&cut);
        if gap == 3.75 {
            // The inclined plane cuts the neighboring cell but solid
            // covers the entire intervening face.
            let q = [4, 5, 5];
            let k = cut.geometry().cell_index(q).unwrap();
            assert!(cut.fluid_volumes()[k] > 0.);
            let f = cut.geometry().face_index(Axis::X, q).unwrap();
            assert_eq!(cut.open_areas(Axis::X)[f], 0.);
            pressure[k] = f64::NAN;
        }
        let center = world([gap, p[1] as f64 + 0.5, p[2] as f64 + 0.5]);
        let expected = quadratic(center) + (3. * H[2].powi(2) - H[1].powi(2)) / 12.;
        let result = mean(&cut, wall, &pressure).unwrap().unwrap();
        assert!(
            (result - expected).abs() < 2e-13,
            "{gap} {result} vs {expected}"
        );
    }
}

#[test]
fn one_and_two_cell_gaps_request_affine_fallback() {
    for gap in [1, 2] {
        let cut = tetrahedron(gap as f64);
        let wall = patch(&cut, [gap - 1, gap + 1, gap + 1]);
        assert_eq!(mean(&cut, wall, &samples(&cut)), Ok(None));
    }
}

#[test]
fn constant_and_large_gauge_preserve_the_local_pressure_change() {
    let cut = tetrahedron(3.75);
    let wall = patch(&cut, [6, 5, 5]);
    let constant = vec![f64::MAX; cut.geometry().cell_len()];
    assert_eq!(mean(&cut, wall, &constant), Ok(Some(f64::MAX)));
    let mut field = samples(&cut);
    let local = mean(&cut, wall, &field).unwrap().unwrap();
    // The binary lattice and integer coefficients make the shifted cell
    // samples exactly representable. Only the final mean rounds.
    let gauge = 2_f64.powi(36);
    for p in &mut field {
        *p += gauge;
    }
    assert_eq!(mean(&cut, wall, &field), Ok(Some(gauge + local)));
}

#[test]
fn malformed_field_and_nonfinite_stencil_samples_are_errors() {
    let cut = tetrahedron(3.75);
    let wall = patch(&cut, [3, 5, 5]);
    let mut field = samples(&cut);
    assert_eq!(
        mean(&cut, wall, &field[1..]),
        Err(VoxelMaterialError::GeometryMismatch)
    );
    assert!(mean(&cut, wall, &field).unwrap().is_some());
    for q in [[3, 5, 5], [2, 5, 5], [1, 5, 5], [2, 6, 5]] {
        let i = cut.geometry().cell_index(q).unwrap();
        let valid = field[i];
        field[i] = f64::INFINITY;
        assert_eq!(
            mean(&cut, wall, &field),
            Err(VoxelMaterialError::ArithmeticFailure)
        );
        field[i] = valid;
    }
}
