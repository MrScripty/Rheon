use rheon::{Axis, CollisionMesh, CutCellError, CutCellGeometry, GridGeometry, MeshPolicy};

const LIMIT: usize = 128 << 20;
const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];

fn near(value: f64, expected: f64, tolerance: f64) {
    assert!(
        (value - expected).abs() <= tolerance,
        "{value} vs {expected}, allowed {tolerance}"
    );
}

fn grid(n: u64) -> GridGeometry {
    GridGeometry::new([n; 3], [1.0 / n as f64; 3], [0.0; 3]).unwrap()
}

fn prism(lo: [f64; 3], hi: [f64; 3]) -> CollisionMesh {
    let points = (0..8)
        .map(|i| std::array::from_fn(|d| if i & (1 << d) == 0 { lo[d] } else { hi[d] }))
        .collect();
    let faces = vec![
        [0, 2, 3],
        [0, 3, 1],
        [4, 5, 7],
        [4, 7, 6],
        [0, 1, 5],
        [0, 5, 4],
        [1, 3, 7],
        [1, 7, 5],
        [3, 2, 6],
        [3, 6, 7],
        [2, 0, 4],
        [2, 4, 6],
    ];
    CollisionMesh::new(points, faces, MeshPolicy::ConvexSolid).unwrap()
}

fn check_surface(cut: &CutCellGeometry, volume: f64, center: [f64; 3], surface: f64) {
    near(cut.solid_volume_m3(), volume, 1e-13);
    let mut area = 0.0;
    let mut integrated = [0.0; 3];
    let mut moment = [[0.0; 3]; 3];
    for wall in cut.walls() {
        assert!(cut.fluid_volumes()[wall.cell] > 0.0);
        let a = wall.area_vector_m2;
        area += a.into_iter().map(|v| v * v).sum::<f64>().sqrt();
        for d in 0..3 {
            integrated[d] += a[d];
            for j in 0..3 {
                moment[d][j] += a[d] * (wall.centroid_m[j] - center[j]);
            }
        }
    }
    near(area, surface, 1e-10 * surface);
    for d in 0..3 {
        near(cut.solid_centroid_m()[d], center[d], 1e-13);
        near(integrated[d], 0.0, 1e-11 * surface);
        for (j, &entry) in moment[d].iter().enumerate() {
            near(entry, if j == d { volume } else { 0.0 }, 1e-10 * volume);
        }
    }
    let full = cut.geometry().cell_volume();
    let displaced = cut.fluid_volumes().iter().map(|&v| full - v).sum::<f64>();
    near(displaced, volume, 1e-11);
}

fn check_cells(cut: &CutCellGeometry) {
    let g = cut.geometry();
    let [nx, ny, nz] = g.counts();
    let mut wall_area = vec![[0.0; 3]; g.cell_len()];
    for w in cut.walls() {
        for (sum, component) in wall_area[w.cell].iter_mut().zip(w.area_vector_m2) {
            *sum += component;
        }
    }
    let mut dry = Vec::new();
    for z in 0..nz {
        for y in 0..ny {
            for x in 0..nx {
                let cell = [x, y, z];
                let i = g.cell_index(cell).unwrap();
                let volume = cut.fluid_volumes()[i];
                assert!((0.0..=g.cell_volume()).contains(&volume));
                if volume == 0.0 {
                    dry.push(cell);
                }
                for (d, axis) in AXES.into_iter().enumerate() {
                    let mut high = cell;
                    high[d] += 1;
                    let a = cut.open_areas(axis);
                    let low = a[g.face_index(axis, cell).unwrap()];
                    let upper = a[g.face_index(axis, high).unwrap()];
                    let full = g.cell_volume() / g.spacing()[d];
                    near(upper - low, wall_area[i][d], 1e-11 * full);
                    if volume == 0.0 {
                        assert_eq!((low, upper), (0.0, 0.0));
                    }
                }
            }
        }
    }
    assert_eq!(dry.len(), cut.occupied_count());
    assert_eq!(dry, cut.dry_cells().collect::<Vec<_>>());
}

#[test]
fn box_matches_analytic_intersections_and_assigns_aligned_walls_to_wet_cells() {
    let g = GridGeometry::new([9, 10, 11], [0.125, 0.25, 0.5], [-1.0, -2.0, -3.0]).unwrap();
    let lo = [-0.875, -1.4375, -1.25];
    let hi = [-0.25, -0.0625, 1.125];
    let cut = CutCellGeometry::from_convex_mesh(&g, &prism(lo, hi), LIMIT).unwrap();
    check_cells(&cut);
    let [a, b, c] = std::array::from_fn(|d| hi[d] - lo[d]);
    check_surface(
        &cut,
        a * b * c,
        std::array::from_fn(|d| (lo[d] + hi[d]) / 2.0),
        2.0 * (a * b + b * c + c * a),
    );
    let [nx, ny, nz] = g.counts();
    let overlap = |d: usize, i: usize| {
        let x = g.origin()[d] + i as f64 * g.spacing()[d];
        ((x + g.spacing()[d]).min(hi[d]) - x.max(lo[d])).max(0.0)
    };
    for z in 0..nz {
        for y in 0..ny {
            for x in 0..nx {
                let p = [x, y, z];
                let solid = overlap(0, x) * overlap(1, y) * overlap(2, z);
                near(
                    cut.fluid_volumes()[g.cell_index(p).unwrap()],
                    g.cell_volume() - solid,
                    1e-14,
                );
            }
        }
    }
    for (d, axis) in AXES.into_iter().enumerate() {
        let [nx, ny, nz] = g.face_counts(axis);
        let a = (d + 1) % 3;
        let b = (d + 2) % 3;
        for z in 0..nz {
            for y in 0..ny {
                for x in 0..nx {
                    let p = [x, y, z];
                    let plane = g.face_position(axis, p).unwrap()[d];
                    let covered = if (lo[d]..=hi[d]).contains(&plane) {
                        overlap(a, p[a]) * overlap(b, p[b])
                    } else {
                        0.0
                    };
                    near(
                        cut.open_areas(axis)[g.face_index(axis, p).unwrap()],
                        g.spacing()[a] * g.spacing()[b] - covered,
                        1e-14,
                    );
                }
            }
        }
    }
    let mut exterior_wall = 0.0;
    for w in cut.walls().iter().filter(|w| w.area_vector_m2[0] < 0.0) {
        assert_eq!(w.cell % nx, 0);
        exterior_wall -= w.area_vector_m2[0];
    }
    near(exterior_wall, b * c, 1e-13);
    let clone = cut.clone();
    assert!(std::ptr::eq(cut.walls(), clone.walls()));
    assert!(cut.allocated_bytes() < LIMIT);
}

#[test]
fn oblique_tetrahedron_retains_volume_surface_and_first_moments_under_refinement() {
    let p = [0.25, 0.25, 0.25];
    let length = 0.5;
    let vertices = vec![
        p,
        [0.75, 0.25, 0.25],
        [0.25, 0.75, 0.25],
        [0.25, 0.25, 0.75],
    ];
    let mut faces = vec![[0, 1, 2], [0, 3, 1], [0, 2, 3], [1, 3, 2]];
    for n in [8, 16, 32] {
        let mesh =
            CollisionMesh::new(vertices.clone(), faces.clone(), MeshPolicy::ConvexSolid).unwrap();
        let cut = CutCellGeometry::from_convex_mesh(&grid(n), &mesh, LIMIT).unwrap();
        check_cells(&cut);
        check_surface(
            &cut,
            length * length * length / 6.0,
            [0.375; 3],
            (3.0 + 3_f64.sqrt()) * length * length / 2.0,
        );
        // On the oblique face x + y + z = 1.25 the area-weighted
        // barycentric coordinates have variance 1/18 and covariance -1/36.
        let mut matrix = [[0.0; 3]; 3];
        for w in cut.walls().iter().filter(|w| w.area_vector_m2[0] > 0.0) {
            let displacement = w.centroid_m.map(|v| v - (0.25 + length / 3.0));
            let weight = w.area_vector_m2[0] / (0.5 * length * length);
            for (i, row) in matrix.iter_mut().enumerate() {
                for (j, value) in row.iter_mut().enumerate() {
                    *value +=
                        weight * (w.covariance_m2()[i][j] + displacement[i] * displacement[j]);
                }
            }
        }
        for (i, row) in matrix.iter().enumerate() {
            for (j, &v) in row.iter().enumerate() {
                near(
                    v,
                    length * length / if i == j { 18.0 } else { -36.0 },
                    1e-14,
                );
            }
        }
        for f in &mut faces {
            f.swap(0, 1);
        }
    }
}

#[test]
fn oblique_tetrahedron_has_the_analytic_shared_aperture_on_a_translated_grid() {
    let g = GridGeometry::new([8; 3], [0.125, 0.25, 0.5], [-1.0, 2.0, -3.0]).unwrap();
    let h = g.spacing();
    // In twentieths of a cell the three edges out of the first vertex
    // have determinant 18433. The x = 60 plane cuts off a tetrahedron
    // at B, intersecting BA, BC and BD at ratios 15/27, 15/25, 15/29.
    let vertices = [
        [48., 42., 42.],
        [75., 44., 45.],
        [50., 68., 53.],
        [46., 51., 72.],
    ]
    .map(|p| std::array::from_fn(|d| g.origin()[d] + h[d] * p[d] / 20.0));
    let mesh = CollisionMesh::new(
        vertices.to_vec(),
        vec![[0, 1, 2], [0, 3, 1], [0, 2, 3], [1, 3, 2]],
        MeshPolicy::ConvexSolid,
    )
    .unwrap();
    let cut = CutCellGeometry::from_convex_mesh(&g, &mesh, LIMIT).unwrap();
    check_cells(&cut);
    let full = g.cell_volume();
    let volume = 18433.0 * full / (6.0 * 20_f64.powi(3));
    near(cut.solid_volume_m3(), volume, 1e-14);
    let tip = volume * 15_f64.powi(3) / (27.0 * 25.0 * 29.0);
    let covered = 3.0 * tip / (0.75 * h[0]);
    near(
        cut.fluid_volumes()[g.cell_index([3, 2, 2]).unwrap()],
        full - tip,
        1e-14,
    );
    near(
        cut.open_areas(Axis::X)[g.face_index(Axis::X, [3, 2, 2]).unwrap()],
        h[1] * h[2] - covered,
        1e-14,
    );
}

#[test]
fn subcell_box_is_retained_and_split_fluid_pockets_are_refused() {
    let g = grid(8);
    let cut = CutCellGeometry::from_convex_mesh(&g, &prism([0.28; 3], [0.34; 3]), LIMIT).unwrap();
    assert_eq!(cut.occupied_count(), 0);
    check_cells(&cut);
    check_surface(&cut, 0.06_f64.powi(3), [0.31; 3], 6.0 * 0.06 * 0.06);
    let slab = prism([0.28, 0.25, 0.25], [0.34, 0.75, 0.75]);
    assert!(matches!(
        CutCellGeometry::from_convex_mesh(&g, &slab, LIMIT),
        Err(CutCellError::UnresolvedCell { .. })
    ));
}

#[test]
fn invalid_and_unaffordable_geometry_is_rejected() {
    let g = grid(8);
    let body = prism([0.25; 3], [0.75; 3]);
    let retained = CutCellGeometry::from_convex_mesh(&g, &body, LIMIT)
        .unwrap()
        .allocated_bytes();
    assert!(matches!(
        CutCellGeometry::from_convex_mesh(&g, &body, retained),
        Err(CutCellError::BufferLimit { required, limit }) if limit == retained && required > limit
    ));
    assert!(matches!(
        CutCellGeometry::from_convex_mesh(&g, &body, 1),
        Err(CutCellError::BufferLimit { limit: 1, .. })
    ));
    let surface = CollisionMesh::new(
        body.vertices().to_vec(),
        body.triangles().to_vec(),
        MeshPolicy::TwoSidedSurface,
    )
    .unwrap();
    assert_eq!(
        CutCellGeometry::from_convex_mesh(&g, &surface, LIMIT),
        Err(CutCellError::NonConvexMesh)
    );
    assert_eq!(
        CutCellGeometry::from_convex_mesh(&g, &prism([0.1; 3], [0.75; 3]), LIMIT),
        Err(CutCellError::ExteriorClearance)
    );
}

#[test]
fn a_positive_fluid_sliver_below_the_volume_resolution_is_rejected() {
    let g = grid(8);
    let mesh = prism([0.25 + 1e-14, 0.25, 0.25], [0.75; 3]);
    assert_eq!(
        CutCellGeometry::from_convex_mesh(&g, &mesh, LIMIT),
        Err(CutCellError::UnresolvedCell {
            cell: g.cell_index([2; 3]).unwrap()
        })
    );
}
fn cylinder(sides: usize) -> CollisionMesh {
    let mut vertices = vec![[0.5, 0.5, 0.25], [0.5, 0.5, 0.75]];
    let mut triangles = Vec::new();
    for i in 0..sides {
        let (sin, cos) = (std::f64::consts::TAU * i as f64 / sides as f64).sin_cos();
        for z in [0.25, 0.75] {
            vertices.push([0.5 + 0.3125 * cos, 0.5 + 0.3125 * sin, z]);
        }
        let a = 2 + 2 * i;
        let b = 2 + 2 * ((i + 1) % sides);
        triangles.extend([
            [0, b, a],
            [1, a + 1, b + 1],
            [a, b, b + 1],
            [a, b + 1, a + 1],
        ]);
    }
    CollisionMesh::new(vertices, triangles, MeshPolicy::ConvexSolid).unwrap()
}

#[test]
fn faceted_cylinder_converges_to_the_analytic_solid_and_fits_128_cubed() {
    let radius = 0.3125;
    let height = 0.5;
    let mut previous = 1.0;
    for sides in [8, 16, 32, 64] {
        let n = if sides == 64 { 128 } else { 24 };
        let g = grid(n);
        let body = cylinder(sides);
        let start = std::time::Instant::now();
        let cut = CutCellGeometry::from_convex_mesh(&g, &body, LIMIT).unwrap();
        eprintln!(
            "{n}³, {sides} sides, {} patches, {} retained bytes in {:?}",
            cut.walls().len(),
            cut.allocated_bytes(),
            start.elapsed()
        );
        let angle = std::f64::consts::TAU / sides as f64;
        let area = 0.5 * sides as f64 * radius * radius * angle.sin();
        let perimeter = 2.0 * sides as f64 * radius * (angle / 2.0).sin();
        check_surface(
            &cut,
            area * height,
            [0.5; 3],
            2.0 * area + perimeter * height,
        );
        let error = (cut.solid_volume_m3() - std::f64::consts::PI * radius * radius * height).abs();
        assert!(error < previous / 3.0);
        previous = error;
    }
}
