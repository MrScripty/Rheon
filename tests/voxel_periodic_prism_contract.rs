//! Independent sections and side moments for a solid crossing a periodic seam.
use rheon::{
    Axis, CollisionMesh, CutCellError as Error, CutCellGeometry as Cut, GridGeometry, MeshPolicy,
};
use std::array;

const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];
const LIMIT: usize = 64 << 20;

// Coordinates and indices below use the span as the local third axis.
fn world<T: Copy>(z: usize, v: [T; 3]) -> [T; 3] {
    array::from_fn(|d| v[(d + 2 - z) % 3])
}

fn shape(z: usize, section: [[f64; 2]; 4], span: [f64; 2], alternate: bool) -> CollisionMesh {
    let vertices = span
        .into_iter()
        .flat_map(|s| section.map(|[x, y]| world(z, [x, y, s])))
        .collect();
    let mut triangles = vec![[0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7]];
    for i in 0..4 {
        let j = (i + 1) % 4;
        if alternate {
            triangles.extend([[i, j, i + 4], [i + 4, j, j + 4]]);
        } else {
            triangles.extend([[i, j, j + 4], [i, j + 4, i + 4]]);
        }
    }
    if alternate {
        for t in &mut triangles {
            t.swap(0, 2);
        }
    }
    CollisionMesh::new(vertices, triangles, MeshPolicy::ConvexSolid).unwrap()
}

fn square(x: f64, y: f64, r: f64) -> [[f64; 2]; 4] {
    [[x + r, y], [x, y + r], [x - r, y], [x, y - r]]
}

fn near(a: f64, b: f64, tolerance: f64) {
    assert!((a - b).abs() <= tolerance, "{a:e} vs {b:e}");
}

fn check_layers(cut: &Cut, z: usize) {
    let grid = cut.geometry();
    let n = grid.counts()[z];
    let stride = grid.counts()[..z].iter().product::<usize>();
    let mut layers = vec![vec![]; n];
    let mut walls = vec![[0.; 3]; grid.cell_len()];
    for &w in cut.walls() {
        let layer = w.cell / stride % n;
        assert!(cut.fluid_volumes()[w.cell] > 0.);
        assert_eq!(w.area_vector_m2[z], 0.);
        assert_eq!(
            w.centroid_m[z],
            grid.origin()[z] + (layer as f64 + 0.5) * grid.spacing()[z]
        );
        near(
            w.covariance_m2()[z][z],
            grid.spacing()[z].powi(2) / 12.,
            1e-16,
        );
        for (a, v) in walls[w.cell].iter_mut().zip(w.area_vector_m2) {
            *a += v;
        }
        let mut relative = w;
        relative.cell -= stride * layer;
        relative.centroid_m[z] = 0.;
        layers[layer].push(relative);
    }
    assert!(layers.windows(2).all(|p| p[0] == p[1]));
    let mut dry = vec![];
    let [nx, ny, _] = grid.counts();
    for (i, &volume) in cut.fluid_volumes().iter().enumerate() {
        let p = [i % nx, i / nx % ny, i / (nx * ny)];
        assert_eq!(
            volume.to_bits(),
            cut.fluid_volumes()[i - stride * p[z]].to_bits()
        );
        if volume == 0. {
            dry.push(p);
        }
        for (d, axis) in AXES.into_iter().enumerate() {
            let faces = cut.open_areas(axis);
            let face = |q| faces[grid.face_index(axis, q).unwrap()];
            let mut lo = p;
            let mut hi = p;
            hi[d] += 1;
            near(face(hi) - face(lo), walls[i][d], 2e-13);
            if volume == 0. {
                assert_eq!((face(lo), face(hi)), (0., 0.));
            }
            let low = face(lo);
            let high = face(hi);
            lo[z] = 0;
            hi[z] = 0;
            assert_eq!(low.to_bits(), face(lo).to_bits());
            assert_eq!(high.to_bits(), face(hi).to_bits());
        }
    }
    assert_eq!(dry, cut.dry_cells().collect::<Vec<_>>());
}

// For nonnegative x,y the diamond area above both coordinates is a
// triangle. Inclusion-exclusion gives the covered area of any rectangle.
fn covered(x: f64, y: f64, h: f64, radius: f64) -> f64 {
    let triangle = |x: f64, y: f64| 0.5 * (radius - x - y).max(0.).powi(2);
    let parts = |v: f64| {
        [
            [v.max(0.), (v + h).max(0.)],
            [(-v - h).max(0.), (-v).max(0.)],
        ]
    };
    let mut area = 0.;
    for [a, b] in parts(x) {
        for [c, d] in parts(y) {
            area += triangle(a, c) + triangle(b, d) - triangle(a, d) - triangle(b, c);
        }
    }
    area
}

#[test]
fn shifted_diamond_keeps_the_analytic_apertures_and_volume_through_the_tip() {
    for (n, shift) in [(8, 0.), (16, 0.25), (32, -0.25), (64, 0.), (128, 0.25)] {
        let h = 1. / n as f64;
        let g = GridGeometry::new([2 * n, n, 4], [h, h, 0.25], [0.; 3]).unwrap();
        let cx = 0.75 + shift * h;
        let r = 0.125 * 2_f64.sqrt();
        let mesh = shape(2, square(cx, 0.5, r), [0., 1.], false);
        let cut = Cut::from_periodic_prism(&g, &mesh, Axis::Z, LIMIT).unwrap();
        assert_eq!(cut.spanning_axis(), Some(Axis::Z));
        assert_eq!(cut.source_mesh(), &mesh);
        near(cut.solid_volume_m3(), 0.0625, 1e-15);
        check_layers(&cut, 2);
        let [nx, ny, _] = g.counts();
        for j in 0..ny {
            for i in 0..nx {
                let x = i as f64 * h - cx;
                let y = j as f64 * h - 0.5;
                let p = [i, j, 0];
                let area = h * h - covered(x, y, h, r);
                near(
                    cut.fluid_volumes()[g.cell_index(p).unwrap()],
                    area * 0.25,
                    2e-16,
                );
                let face = |a| cut.open_areas(a)[g.face_index(a, p).unwrap()];
                near(face(Axis::Z), area, 5e-16);
                let width = |u: f64, v: f64| {
                    let half = (r - u.abs()).max(0.);
                    h - ((v + h).min(half) - v.max(-half)).max(0.)
                };
                near(face(Axis::X), width(x, y) * 0.25, 2e-15);
                near(face(Axis::Y), width(y, x) * 0.25, 2e-15);
            }
        }
    }
}

#[test]
fn all_span_directions_preserve_rectangular_wall_moments_and_winding() {
    for (z, axis) in AXES.into_iter().enumerate() {
        let grid = GridGeometry::new(
            world(z, [16, 12, 5]),
            world(z, [0.125, 0.25, 0.5]),
            world(z, [-1., -1.5, 1.]),
        )
        .unwrap();
        let center = world(z, [0., 0., 2.25]);
        let r = 0.5;
        let build = |alternate| {
            let mesh = shape(z, square(0., 0., r), [1., 3.5], alternate);
            Cut::from_periodic_prism(&grid, &mesh, axis, LIMIT).unwrap()
        };
        let cut = build(false);
        let other = build(true);
        assert_eq!(cut.spanning_axis(), Some(axis));
        assert_eq!(cut.fluid_volumes(), other.fluid_volumes());
        assert_eq!(cut.walls(), other.walls());
        for a in AXES {
            assert_eq!(cut.open_areas(a), other.open_areas(a));
        }
        check_layers(&cut, z);
        assert_eq!(cut.solid_centroid_m(), center);
        near(cut.solid_volume_m3(), 1.25, 1e-15);
        let mut surface = 0.;
        let mut second = [[0.; 3]; 3];
        for w in cut.walls() {
            let area = w
                .area_vector_m2
                .into_iter()
                .map(|v| v * v)
                .sum::<f64>()
                .sqrt();
            surface += area;
            for d in 0..3 {
                for j in 0..3 {
                    second[d][j] += area
                        * (w.covariance_m2()[d][j]
                            + (w.centroid_m[d] - center[d]) * (w.centroid_m[j] - center[j]));
                }
            }
        }
        near(surface, 4. * r * 2_f64.sqrt() * 2.5, 1e-13);
        for (i, row) in second.into_iter().enumerate() {
            for (j, value) in row.into_iter().enumerate() {
                let expected = if i != j {
                    0.
                } else if i == z {
                    2.5 * 2.5 / 12.
                } else {
                    r * r / 3.
                };
                near(value / surface, expected, 1e-14);
            }
        }
    }
}

fn rectangle(left: f64, right: f64) -> [[f64; 2]; 4] {
    [[left, 0.25], [right, 0.25], [right, 0.75], [left, 0.75]]
}

#[test]
fn side_subdivision_preserves_the_triangular_cross_section() {
    let g = GridGeometry::new([8; 3], [0.125; 3], [0.; 3]).unwrap();
    let section = [[0.25, 0.25], [0.75, 0.25], [0.25, 0.75]];
    let mut vertices: Vec<_> = [0., 1.]
        .into_iter()
        .flat_map(|s| section.map(|[x, y]| [x, y, s]))
        .collect();
    let mut triangles = vec![[0, 2, 1], [3, 4, 5]];
    for i in 0..3 {
        let j = (i + 1) % 3;
        let center = vertices.len();
        vertices.push(array::from_fn(|d| {
            (vertices[i][d] + vertices[j + 3][d]) / 2.
        }));
        for [a, b] in [[i, j], [j, j + 3], [j + 3, i + 3], [i + 3, i]] {
            triangles.push([a, b, center]);
        }
    }
    let mesh = CollisionMesh::new(vertices, triangles, MeshPolicy::ConvexSolid).unwrap();
    let cut = Cut::from_periodic_prism(&g, &mesh, Axis::Z, LIMIT).unwrap();
    check_layers(&cut, 2);
    assert_eq!(cut.walls().len(), 12 * 8);
    assert_eq!(cut.solid_volume_m3(), 0.125);
    assert_eq!(cut.solid_centroid_m(), [5. / 12., 5. / 12., 0.5]);
    for i in 2..6 {
        let cell = g.cell_index([i, 7 - i, 0]).unwrap();
        assert_eq!(cut.fluid_volumes()[cell], 0.5 * g.cell_volume());
    }
}

#[test]
fn aligned_and_partial_sections_have_exact_blockage_in_every_layer() {
    let g = GridGeometry::new([8; 3], [0.125; 3], [0.; 3]).unwrap();
    for offset in [0., 0.03125] {
        let mesh = shape(2, rectangle(0.25 + offset, 0.75 + offset), [0., 1.], false);
        let cut = Cut::from_periodic_prism(&g, &mesh, Axis::Z, LIMIT).unwrap();
        check_layers(&cut, 2);
        assert_eq!(cut.walls().len(), if offset == 0. { 128 } else { 144 });
        assert_eq!(cut.occupied_count(), if offset == 0. { 128 } else { 96 });
        for i in 0..8 {
            let lo = i as f64 / 8.;
            let width = ((lo + 0.125).min(0.75 + offset) - lo.max(0.25 + offset)).max(0.);
            let area = (0.125 - width) * 0.125;
            assert_eq!(
                cut.fluid_volumes()[g.cell_index([i, 2, 0]).unwrap()],
                area * 0.125
            );
            assert_eq!(
                cut.open_areas(Axis::Z)[g.face_index(Axis::Z, [i, 2, 8]).unwrap()],
                area
            );
        }
        for w in cut.walls() {
            if w.area_vector_m2[0] < 0. {
                assert_eq!(w.cell % 8, if offset == 0. { 1 } else { 2 });
            }
        }
    }
}

#[test]
fn rejects_cells_with_two_disconnected_pockets_or_an_unresolvable_sliver() {
    let g = GridGeometry::new([128, 64, 4], [1. / 64., 1. / 64., 0.25], [0.; 3]).unwrap();
    let diamond = shape(
        2,
        square(0.75 + 0.5 / 64., 0.5, 0.125 * 2_f64.sqrt()),
        [0., 1.],
        false,
    );
    // In cell units the lower tip is at (48.5, 32 - 8 sqrt(2)). The
    // half-width at y=21 is <0.5, at y=22 it is >0.5. This leaves two
    // isolated fluid triangles against the low Y edge in the cell above.
    assert_eq!(
        Cut::from_periodic_prism(&g, &diamond, Axis::Z, LIMIT),
        Err(Error::UnresolvedCell {
            cell: g.cell_index([48, 21, 0]).unwrap()
        })
    );

    let g = GridGeometry::new([8; 3], [0.125; 3], [0.; 3]).unwrap();
    let sliver = shape(2, rectangle(0.25 + 1e-14, 0.75), [0., 1.], false);
    assert_eq!(
        Cut::from_periodic_prism(&g, &sliver, Axis::Z, LIMIT),
        Err(Error::UnresolvedCell {
            cell: g.cell_index([2, 2, 0]).unwrap()
        })
    );
}

#[test]
fn accepts_only_a_convex_extrusion_between_exactly_one_pair_of_period_planes() {
    let grid = GridGeometry::new([8; 3], [0.125; 3], [0.; 3]).unwrap();
    let section = rectangle(0.25, 0.75);
    let mesh = shape(2, section, [0., 1.], false);
    let make = |mesh: &CollisionMesh| Cut::from_periodic_prism(&grid, mesh, Axis::Z, LIMIT);
    assert_eq!(
        Cut::from_closed_mesh(&grid, &mesh, LIMIT),
        Err(Error::ExteriorClearance)
    );
    assert_eq!(
        Cut::from_convex_mesh(&grid, &mesh, LIMIT),
        Err(Error::ExteriorClearance)
    );
    assert_eq!(
        Cut::from_periodic_prism(&grid, &mesh, Axis::X, LIMIT),
        Err(Error::ExteriorClearance)
    );
    for span in [[0., 0.875], [0.125, 1.], [-0.125, 1.]] {
        assert_eq!(
            make(&shape(2, section, span, false)),
            Err(Error::ExteriorClearance)
        );
    }
    assert_eq!(
        make(&shape(2, rectangle(0.0625, 0.75), [0., 1.], false)),
        Err(Error::ExteriorClearance)
    );
    let finite = shape(2, section, [0.25, 0.75], false);
    assert_eq!(
        Cut::from_convex_mesh(&grid, &finite, LIMIT)
            .unwrap()
            .spanning_axis(),
        None
    );
    let surface = CollisionMesh::new(
        mesh.vertices().to_vec(),
        mesh.triangles().to_vec(),
        MeshPolicy::TwoSidedSurface,
    )
    .unwrap();
    assert_eq!(make(&surface), Err(Error::NonConvexMesh));
    for taper in [false, true] {
        let mut vertices = mesh.vertices().to_vec();
        for p in &mut vertices[4..] {
            p[0] += if taper { (0.5 - p[0]) * 0.125 } else { 0.03125 };
        }
        let tilted =
            CollisionMesh::new(vertices, mesh.triangles().to_vec(), MeshPolicy::ConvexSolid)
                .unwrap();
        assert_eq!(make(&tilted), Err(Error::InvalidShell));
    }

    // A tilt of one representable step is lost when forming the projected
    // triangle normal from either distant neighbour of the left tip.
    let diamond = shape(2, square(0.5, 0.5, 0.375), [0., 1.], false);
    let mut vertices = diamond.vertices().to_vec();
    vertices[6][0] = vertices[6][0].next_up();
    let mut triangles = diamond.triangles().to_vec();
    triangles[9].rotate_left(1);
    let tilted = CollisionMesh::new(vertices, triangles, MeshPolicy::ConvexSolid).unwrap();
    assert_eq!(make(&tilted).err(), Some(Error::InvalidShell));
}

#[test]
fn prism_capacity_includes_transient_scratch_and_source_geometry() {
    let mesh = shape(2, square(0.5, 0.5, 0.2), [0., 1.], false);
    let grid = GridGeometry::new([16; 3], [0.0625; 3], [0.; 3]).unwrap();
    let make = |limit| Cut::from_periodic_prism(&grid, &mesh, Axis::Z, limit);
    let cut = make(LIMIT).unwrap();
    let required = cut.construction_bytes();
    assert!(cut.allocated_bytes() > cut.source_mesh().allocated_bytes());
    assert!(required > cut.allocated_bytes());
    assert_eq!(make(required).unwrap(), cut);
    assert_eq!(
        make(required - 1),
        Err(Error::BufferLimit {
            required,
            limit: required - 1
        })
    );
    assert!(matches!(make(0), Err(Error::BufferLimit { limit: 0, .. })));
    let invalid = GridGeometry::new([16, 16, 3], [0.0625, 0.0625, 1. / 3.], [0.; 3]).unwrap();
    assert_eq!(
        Cut::from_periodic_prism(&invalid, &mesh, Axis::Z, LIMIT),
        Err(Error::UnsupportedGrid)
    );
}
