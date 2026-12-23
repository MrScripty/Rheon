use super::*;
use crate::{
    CollisionMesh, GridGeometry, MeshPolicy, solid_mask::OccupiedSolid,
    voxel_material::MaterialPair,
};

const LIMIT: usize = 32 << 20;

impl Interface<'_> {
    fn swept(&self, d: usize, high: bool, c: f64) -> Result<f64> {
        self.face_average(d, high, c, [0.; 3])
    }
}

fn state(cut: CutCellGeometry) -> State {
    let grid = cut.geometry().clone();
    let periodic = Axis::ALL.map(|axis| cut.spanning_axis() == Some(axis));
    let f = vec![0.; grid.cell_len()];
    State::new_with_solid(
        grid,
        MaterialPair::water_air(),
        &f,
        periodic,
        Some(OccupiedSolid::Cut(cut)),
        LIMIT,
    )
    .unwrap()
}

fn prism(points: &[[f64; 2]], reverse: bool) -> State {
    let grid = GridGeometry::new([8; 3], [0.125, 0.25, 0.5], [-1., 2., -3.]).unwrap();
    let size = points.len();
    let mut vertices = Vec::new();
    let mut triangles = Vec::new();
    for z in [0., 8.] {
        for &[x, y] in points {
            vertices.push(array::from_fn(|d| {
                grid.origin()[d] + grid.spacing()[d] * [x, y, z][d]
            }));
        }
    }
    for i in 1..size - 1 {
        triangles.push([0, i + 1, i]);
        triangles.push([size, size + i, size + i + 1]);
    }
    for i in 0..size {
        let j = (i + 1) % size;
        triangles.extend([[i, j, j + size], [i, j + size, i + size]]);
    }
    if reverse {
        for triangle in &mut triangles {
            triangle.swap(1, 2);
        }
    }
    let body = CollisionMesh::new(vertices, triangles, MeshPolicy::ConvexSolid).unwrap();
    state(CutCellGeometry::from_periodic_prism(&grid, &body, Axis::Z, LIMIT).unwrap())
}

fn near(actual: f64, expected: f64) {
    assert!(
        (0.0..=1.0).contains(&actual) && (actual - expected).abs() < 2e-12,
        "{actual:e} vs {expected:e}"
    );
}

#[test]
fn transverse_motion_changes_the_mean_trace_in_a_half_open_slot() -> Result<()> {
    // The right half of this cell is open. Both Y and Z have a
    // constant wet section, including the periodic extrusion in Z.
    let state = prism(&[[2., 2.], [2.5, 2.], [2.5, 3.], [2., 3.]], false);
    for (face, axis) in [(1, 2), (2, 1)] {
        for (sign, water) in [(1., 0.25), (-1., 0.75)] {
            let mut normal = [0.; 3];
            normal[axis] = sign;
            let plane = fit(&state, [2, 2, 3], normal, water)?.unwrap();
            for travel in [-0.125, 0.125] {
                let mut drift = [0.; 3];
                drift[axis] = travel;
                for high in [false, true] {
                    near(
                        plane.face_average(face, high, 0.125, drift)?,
                        water + 0.5 * sign * travel,
                    );
                }
            }
        }
    }
    Ok(())
}

#[test]
fn oblique_prism_uses_the_wet_wedge_and_the_swept_wet_volume() -> Result<()> {
    // Local wet triangle x+y > 1. At x <= 1/2 its volume is 1/8 of
    // the cell and 1/4 of the available fluid. An outgoing high-Y slab
    // of thickness w has wet area w-w²/2, water area w/2-w²/2.
    for reverse in [true, false] {
        let s = prism(&[[2., 2.], [3., 2.], [2., 3.]], reverse);
        for k in [0, 3, 7] {
            for (direction, water) in [(1., 0.25), (-1., 0.75)] {
                let plane = fit(&s, [2, 2, k], [direction, 0., 0.], water)?.unwrap();
                for w in [0.125, 0.25] {
                    let c = 2. * w - w * w;
                    let expected = (1. - w) / (2. - w);
                    near(
                        plane.swept(1, true, c)?,
                        if direction > 0. {
                            expected
                        } else {
                            1. - expected
                        },
                    );
                    near(plane.swept(0, true, c)?, f64::from(direction < 0.));
                    for high in [false, true] {
                        near(plane.swept(2, high, c)?, water);
                    }
                }
            }
        }
    }
    Ok(())
}

fn tetrahedron() -> State {
    let grid = GridGeometry::new([8; 3], [1.; 3], [0.; 3]).unwrap();
    let mesh = CollisionMesh::new(
        vec![[2., 2., 2.], [3., 2., 2.], [2., 3., 2.], [2., 2., 3.]],
        vec![[0, 1, 2], [0, 3, 1], [0, 2, 3], [1, 3, 2]],
        MeshPolicy::ConvexSolid,
    )
    .unwrap();
    state(CutCellGeometry::from_convex_mesh(&grid, &mesh, LIMIT).unwrap())
}

#[test]
fn a_three_dimensional_corner_obeys_analytic_volume_and_trace() -> Result<()> {
    let s = tetrahedron();
    // Corner removed where x+y+z <= 1. Half a cube less the 1/6
    // corner beneath x+y+z = 1.5 leaves 2/5 of the wet volume.
    let plane = fit(&s, [2; 3], [1.; 3], 0.4)?.unwrap();
    near(plane.offset / 3., 0.5);
    // Slab x > 3/4. Water between the two parallel planes.
    let wet = 0.25 - 0.25_f64.powi(3) / 6.;
    let water = (0.75_f64.powi(3) - 0.5_f64.powi(3) - 0.25_f64.powi(3)) / 6.;
    for d in 0..3 {
        near(plane.swept(d, true, wet * 6. / 5.)?, water / wet);
    }
    Ok(())
}

#[test]
fn a_thin_wet_layer_and_tiny_face_flux_remain_bounded() -> Result<()> {
    let h = 1. / 65536.;
    let s = prism(&[[2. + h, 2.], [4., 2.], [4., 5.], [2. + h, 5.]], false);
    let p = [2, 3, 4];
    let plane = fit(&s, p, [1., 0., 0.], 0.375)?.unwrap();
    near(plane.offset / h, 0.375);
    near(plane.swept(0, false, 0.5)?, 0.75);
    for c in [0.01, 1e-30, 1e-170, 1e-300, f64::from_bits(1)] {
        near(plane.swept(0, false, c)?, 1.);
        near(plane.swept(2, false, c)?, 0.375);
    }
    // A tiny wedge x+y <= s has area s²/2 within the wet layer.
    // The inner half of its X extent contains 3/4 of that area.
    for f in [1e-30, 1e-130, 1e-280] {
        let plane = fit(&s, p, [1., 1., 0.], f)?.unwrap();
        let width = (2. * h * f).sqrt();
        assert!((plane.offset / width - 1.).abs() < 1e-12);
        let trace = plane.swept(0, false, 0.5 * width / h)?;
        assert!((trace / width - 0.75).abs() < 1e-12);
    }
    assert!(fit(&s, p, [0.; 3], 0.375)?.is_none());
    assert!(matches!(
        fit(&s, p, [1.; 3], f64::NAN),
        Err(Error::InvalidFraction { .. })
    ));
    Ok(())
}

#[test]
fn a_reconstructed_plane_grazing_the_paddle_cap_counts_the_cap_once() {
    // Real 60/m paddle, near t = 0.1875 s. The horizontal cap fills
    // the whole projected square. Three vertices of the clipped second
    // triangle round onto the PLIC plane and two are just outside it.
    let y = 0.5999999999999996;
    let a = 0.1734711990606974;
    let b = 0.7394041965161984;
    let mut left = Polygon::default();
    let mut right = Polygon::default();
    for [u, v] in [[0., 1.], [0., a], [b, 1.]] {
        left.push([y, u, v]);
    }
    for [u, v] in [[1., 0.], [1., 1.], [b, 1.], [0., a], [0., 0.]] {
        right.push([y, u, v]);
    }
    for z in [-1., 0., 1.] {
        for shift in [-f64::EPSILON, 0., f64::EPSILON] {
            let gate = Some((
                [1., 1.3918684385616073e-39, z * 1.6112088891634816e-16],
                y + shift,
            ));
            let solid = left.slab(1., gate) + right.slab(1., gate);
            let analytic = Polygon::SQUARE.under(gate).min(y);
            assert!(
                (solid - analytic).abs() < 2e-15,
                "{gate:?} {solid} vs {analytic}"
            );
        }
    }
}

#[test]
fn opposite_sweeps_partition_the_wet_volume_in_all_directions() -> Result<()> {
    let s = tetrahedron();
    for n in [[-0.3, 1., 0.2], [0., -0.1, -1.], [1., 1e-16, -0.5], [1.; 3]] {
        for f in [0.001, 0.25, 0.5, 0.75, 0.999] {
            let plane = fit(&s, [2; 3], n, f)?.unwrap();
            let reversed = fit(&s, [2; 3], n.map(|v| -v), 1. - f)?.unwrap();
            for d in 0..3 {
                let lo = plane.swept(d, false, 0.5)?;
                let hi = plane.swept(d, true, 0.5)?;
                near((lo + hi) * 0.5, f);
                near(reversed.swept(d, false, 0.5)?, 1. - lo);
            }
        }
    }
    Ok(())
}

#[test]
fn reentrant_corner_in_the_cad_bracket_is_not_a_filled_cube() -> Result<()> {
    use crate::mesh_import::{MeshPlacement, import_mesh};
    use std::path::Path;
    let grid = GridGeometry::new([16; 3], [1. / 16.; 3], [0.; 3]).unwrap();
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/scenes/cut-bracket.obj");
    let data = import_mesh(&path, MeshPlacement::default()).unwrap();
    let mesh =
        CollisionMesh::new(data.vertices, data.triangles, MeshPolicy::TwoSidedSurface).unwrap();
    let s = state(CutCellGeometry::from_closed_mesh(&grid, &mesh, LIMIT).unwrap());
    // In cell (6,6,8) the notch begins at (0.72,0.72), leaving a
    // .28 by .28 wet square. x+y <= 1.72 cuts it in half. The average
    // height below the diagonal in the upper quarter of X is 1/8.
    let plane = fit(&s, [6, 6, 8], [1., 1., 0.], 0.5)?.unwrap();
    near(plane.offset / 2., 0.86);
    near(plane.swept(0, true, 0.25)?, 0.125);
    near(plane.swept(1, true, 0.25)?, 0.125);
    near(plane.swept(2, false, 0.25)?, 0.5);
    Ok(())
}

#[test]
fn dense_shells_exceeding_the_stack_cache_keep_every_facet() -> Result<()> {
    let points = (0..40)
        .map(|i| {
            let (sin, cos) = (i as f64 * std::f64::consts::TAU / 40.).sin_cos();
            [2.5 + 0.25 * cos, 2.5 + 0.25 * sin]
        })
        .collect::<Vec<_>>();
    let s = prism(&points, false);
    let p = [2, 2, 3];
    let column = Columns::new(s.cut_cell_geometry().unwrap(), p, 2, false)?;
    assert!(column.count > CACHE);
    let plane = fit(&s, p, [0., 0., 1.], 0.375)?.unwrap();
    near(plane.offset, 0.375);
    near(plane.swept(2, false, 0.5)?, 0.75);
    near(plane.swept(2, true, 0.5)?, 0.);
    Ok(())
}
