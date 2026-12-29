use super::*;
use crate::{GridGeometry, MeshPolicy};
mod extrusion;
mod trace;

const P: [usize; 3] = [3, 4, 5];
const EPS: f64 = 2e-12;
const SUB: Bounds = Bounds {
    lo: [0.0625, 0.125, 0.03125],
    hi: [0.75, 0.8125, 0.9375],
};

fn grid() -> GridGeometry {
    GridGeometry::new([16; 3], [0.125, 0.0625, 0.25], [-0.75, 0.25, -1.]).unwrap()
}

fn mesh(
    vertices: &[Point],
    mut faces: Vec<[usize; 3]>,
    policy: MeshPolicy,
    reverse: bool,
) -> CollisionMesh {
    let scale = Scale::new(&grid()).unwrap();
    let vertices = vertices
        .iter()
        .map(|v| scale.world(array::from_fn(|d| P[d] as f64 + v[d])))
        .collect();
    if reverse {
        for triangle in &mut faces {
            triangle.swap(1, 2);
        }
    }
    CollisionMesh::new(vertices, faces, policy).unwrap()
}

fn section(mesh: &CollisionMesh) -> Section<'_> {
    let scale = Scale::new(&grid()).unwrap();
    let sign = Shell::new(mesh, &scale).unwrap().orientation();
    Shell::with_orientation(mesh, &scale, sign)
        .unwrap()
        .local(P)
        .unwrap()
}

fn close(x: f64, y: f64) {
    assert!((x - y).abs() < EPS, "{x:.16e} vs {y:.16e}");
}

fn compare(a: Integral, b: Integral) {
    close(a.value, b.value);
    for (actual, expected) in a.moment.into_iter().zip(b.moment) {
        close(actual, expected);
    }
}

fn difference(a: Integral, b: Integral) -> Integral {
    Integral {
        value: a.value - b.value,
        moment: array::from_fn(|i| a.moment[i] - b.moment[i]),
    }
}

fn rectangular(bounds: Bounds, face: Option<(usize, f64)>) -> Integral {
    let mut center = array::from_fn(|i| 0.5 * (bounds.lo[i] + bounds.hi[i]));
    let mut value = 1.;
    for i in 0..3 {
        if let Some((d, at)) = face
            && d == i
        {
            center[d] = at;
            continue;
        }
        value *= bounds.hi[i] - bounds.lo[i];
    }
    Integral {
        value,
        moment: center.map(|v| v * value),
    }
}

fn tetra(vertices: &[Point; 4], reverse: bool) -> CollisionMesh {
    mesh(
        vertices,
        vec![[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]],
        MeshPolicy::ConvexSolid,
        reverse,
    )
}

// Integrate x+y+z≤k by subtracting translates of a right simplex at all
// upper bounds. Dropping the fixed coordinate gives its planar section.
// Differentiation in k gives the sloped wall projected onto any axis.
fn simplex(bounds: Bounds, k: f64, face: Option<(usize, f64)>, slope: bool) -> Integral {
    let mut out = Integral::default();
    for mask in 0..8usize {
        if face.is_some_and(|(d, _)| mask & (1 << d) != 0) {
            continue;
        }
        let mut corner: Point = array::from_fn(|i| {
            if mask & (1 << i) == 0 {
                bounds.lo[i]
            } else {
                bounds.hi[i]
            }
        });
        if let Some((i, at)) = face {
            corner[i] = at;
        }
        let t = (k - corner.into_iter().sum::<f64>()).max(0.);
        let sign = if mask.count_ones() % 2 == 0 { 1. } else { -1. };
        let (value, shift) = if face.is_some() || slope {
            (sign * t * t * 0.5, t / 3.)
        } else {
            (sign * t * t * t / 6., t * 0.25)
        };
        out.value += value;
        for (i, m) in out.moment.iter_mut().enumerate() {
            *m += value
                * (corner[i]
                    + if face.is_some_and(|(d, _)| d == i) {
                        0.
                    } else {
                        shift
                    });
        }
    }
    out
}

#[test]
fn inclined_tetrahedron_sections_moments_walls_and_parallel_planes() {
    for reverse in [false, true] {
        let source = tetra(
            &[[0.; 3], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            reverse,
        );
        let query = section(&source);
        for bounds in [
            Bounds::CELL,
            SUB,
            Bounds {
                lo: [0.02, 0.01, 0.03],
                hi: [0.3, 0.2, 0.15],
            },
        ] {
            let full = rectangular(bounds, None);
            let solid = simplex(bounds, 1., None, false);
            let wet = difference(full, solid);
            compare(query.volume(bounds).unwrap(), wet);
            for axis in Axis::ALL {
                let d = axis.index();
                for t in [0., 0.25, 0.5, 1.] {
                    let at = bounds.lo[d] + t * (bounds.hi[d] - bounds.lo[d]);
                    let face = Some((d, at));
                    let expected =
                        difference(rectangular(bounds, face), simplex(bounds, 1., face, false));
                    compare(query.aperture(bounds, axis, at).unwrap(), expected);
                }
            }
            let mut wall = Integral::default();
            query
                .walls(bounds, |n, surface| {
                    for nd in n {
                        close(nd, 1. / 3f64.sqrt());
                    }
                    wall.value += n[0] * surface.value;
                    for d in 0..3 {
                        wall.moment[d] += n[0] * surface.moment[d];
                    }
                    Ok(())
                })
                .unwrap();
            compare(wall, simplex(bounds, 1., None, true));
            for k in [-0.1, 0.1, 0.875, 1., 1.15, 1.75, 2.5, 3.1] {
                let expected = (simplex(bounds, k, None, false).value - solid.value).max(0.);
                close(query.clip_volume(bounds, [1.; 3], k).unwrap(), expected);
                close(
                    query.clip_volume(bounds, [-1.; 3], -k).unwrap(),
                    wet.value - expected,
                );
            }
        }
    }
}

fn dot(x: Point, y: Point) -> f64 {
    x.into_iter().zip(y).map(|(a, b)| a * b).sum()
}

// Exact truncated-power formula over independent box coordinates.
fn box_under(bounds: Bounds, n: Point, k: f64) -> f64 {
    let corner = array::from_fn(|d| {
        if n[d] < 0. {
            bounds.hi[d]
        } else {
            bounds.lo[d]
        }
    });
    let shift = k - dot(corner, n);
    let span: Point = array::from_fn(|d| n[d].abs() * (bounds.hi[d] - bounds.lo[d]));
    let mut value = 0.;
    for mask in 0..8usize {
        let mut s = shift;
        for (d, w) in span.into_iter().enumerate() {
            if mask & (1 << d) != 0 {
                s -= w;
            }
        }
        let sign = if mask.count_ones() % 2 == 0 { 1. } else { -1. };
        value += sign * s.max(0.).powi(3);
    }
    value / (6. * n.into_iter().map(f64::abs).product::<f64>())
}

#[test]
fn arbitrary_plane_in_a_subbox_matches_the_simplex_cumulative_distribution() {
    let tetrahedron = [
        [0.125, 0.25, 0.25],
        [0.625, 0.3125, 0.375],
        [0.375, 0.6875, 0.5],
        [0.3125, 0.375, 0.8125],
    ];
    let source = tetra(&tetrahedron, false);
    let query = section(&source);
    let [a, b, c, d] = tetrahedron;
    let v = dot(normal([a, b, c]), array::from_fn(|i| d[i] - a[i])).abs() / 6.;
    compare(
        query.volume(SUB).unwrap(),
        difference(
            rectangular(SUB, None),
            Integral {
                value: v,
                moment: array::from_fn(|i| v * 0.25 * (a[i] + b[i] + c[i] + d[i])),
            },
        ),
    );
    for n in [
        [1., -0.5, 0.375],
        [-0.5, 1., 0.625],
        [0.375, 0.75, -1.],
        [-0.55, -1.2, -0.8],
    ] {
        let levels = tetrahedron.map(|x| dot(n, x));
        let center = dot(n, [0.375, 0.375, 0.375]);
        for i in -6..=6 {
            let k = center + f64::from(i) / 16.;
            let mut fraction = 0.;
            for (j, &s) in levels.iter().enumerate() {
                let product = levels
                    .iter()
                    .enumerate()
                    .filter(|&(l, _)| l != j)
                    .map(|(_, q)| q - s)
                    .product::<f64>();
                assert_ne!(product, 0.);
                fraction += (k - s).max(0.).powi(3) / product;
            }
            let exact = box_under(SUB, n, k) - fraction * v;
            close(query.clip_volume(SUB, n, k).unwrap(), exact);
            close(
                query
                    .clip_volume(SUB, n.map(|x| x * 1e12), k * 1e12)
                    .unwrap(),
                exact,
            );
        }
    }
}

#[test]
fn adjacent_cell_owns_aligned_wall_and_both_measure_the_same_blocked_trace() {
    let source = tetra(&[[0.; 3], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.]], false);
    let shell = Shell::new(&source, &Scale::new(&grid()).unwrap()).unwrap();
    for axis in Axis::ALL {
        let d = axis.index();
        let mut neighbor = P;
        neighbor[d] -= 1;
        let left = shell.local(neighbor).unwrap();
        let right = shell.local(P).unwrap();
        let a = left.aperture(Bounds::CELL, axis, 1.).unwrap();
        let b = right.aperture(Bounds::CELL, axis, 0.).unwrap();
        close(a.value, 0.5);
        close(a.value, b.value);
        for i in 0..3 {
            if d != i {
                close(a.moment[i], b.moment[i]);
            }
        }
        compare(
            left.volume(Bounds::CELL).unwrap(),
            rectangular(Bounds::CELL, None),
        );
        let mut area = 0.;
        left.walls(Bounds::CELL, |n, patch| {
            assert_eq!(n[d], -1.);
            area += patch.value;
            Ok(())
        })
        .unwrap();
        close(area, 0.5);
        right
            .facets(Bounds::CELL, |n, _| {
                assert!(n[d] > 0.);
                Ok(())
            })
            .unwrap();
    }
}

#[test]
fn disjoint_shells_on_a_line_have_independent_local_measures() {
    let g = grid();
    let original = tetra(
        &[
            [0.125; 3],
            [0.875, 0.125, 0.125],
            [0.125, 0.875, 0.125],
            [0.125, 0.125, 0.875],
        ],
        true,
    );
    let translated = CollisionMesh::new(
        original
            .vertices()
            .iter()
            .map(|&[x, y, z]| [x + 4. * g.spacing()[0], y, z])
            .collect(),
        original
            .triangles()
            .iter()
            .map(|&[a, b, c]| [a, c, b])
            .collect(),
        original.policy(),
    )
    .unwrap();
    let cut =
        crate::CutCellGeometry::from_closed_bodies(&g, &[&original, &translated], 8 << 20).unwrap();
    let shell = Shell::new(cut.source_mesh(), &Scale::new(&g).unwrap()).unwrap();
    for x in [P[0], P[0] + 4] {
        let query = shell.local([x, P[1], P[2]]).unwrap();
        close(
            query.volume(Bounds::CELL).unwrap().value,
            1. - 0.75f64.powi(3) / 6.,
        );
        close(
            query.aperture(Bounds::CELL, Axis::X, 0.25).unwrap().value,
            1. - 0.625f64.powi(2) / 2.,
        );
        close(
            query.clip_volume(Bounds::CELL, [1., 0., 0.], 0.5).unwrap(),
            0.5 - (0.75f64.powi(3) - 0.375f64.powi(3)) / 6.,
        );
    }
}

/// A bumpy ball with many facets in and around the voxel.
fn bumpy(center: Point, radius: f64) -> CollisionMesh {
    const N: usize = 12;
    let turn = std::f64::consts::PI / N as f64;
    let mut vertices = Vec::new();
    for i in 1..N {
        for j in 0..2 * N {
            let (s, c) = (i as f64 * turn).sin_cos();
            let (t, u) = (j as f64 * turn).sin_cos();
            let r = radius * (1. + 0.05 * ((3 * i + 5 * j) % 7) as f64 / 7.);
            vertices.push([
                center[0] + r * s * u,
                center[1] + r * s * t,
                center[2] + r * c,
            ]);
        }
    }
    let [top, bottom] = [vertices.len(), vertices.len() + 1];
    vertices.push([center[0], center[1], center[2] + radius]);
    vertices.push([center[0], center[1], center[2] - radius]);
    let at = |i: usize, j: usize| (i - 1) * 2 * N + j % (2 * N);
    let mut faces = Vec::new();
    for j in 0..2 * N {
        faces.push([top, at(1, j), at(1, j + 1)]);
        faces.push([bottom, at(N - 1, j + 1), at(N - 1, j)]);
        for i in 1..N - 1 {
            faces.push([at(i, j), at(i + 1, j), at(i + 1, j + 1)]);
            faces.push([at(i, j), at(i + 1, j + 1), at(i, j + 1)]);
        }
    }
    mesh(&vertices, faces, MeshPolicy::TwoSidedSurface, false)
}

#[test]
fn gathered_facets_measure_exactly_as_a_search_of_the_mesh() {
    let mut patches = 0;
    for (center, radius) in [([0.4, 0.5, 0.45], 0.4), ([0.1, -0.3, 0.7], 0.8)] {
        let ball = bumpy(center, radius);
        let gathered = section(&ball);
        let mut searched = section(&ball);
        searched.near = array::from_fn(|_| OnceCell::from(None));
        for n in 0..216 {
            let index = [n % 6, n / 6 % 6, n / 36];
            let lo = index.map(|i| i as f64 / 8.);
            let bounds = Bounds {
                lo,
                hi: array::from_fn(|d| (lo[d] + [0.125, 0.25, 0.375][(n + d) % 3]).min(1.)),
            };
            let both = [&gathered, &searched].map(|s| {
                let mut measured = vec![s.volume(bounds).unwrap()];
                for axis in Axis::ALL {
                    let d = axis.index();
                    for at in [bounds.lo[d], bounds.hi[d]] {
                        measured.push(s.aperture(bounds, axis, at).unwrap());
                    }
                }
                s.walls(bounds, |_, patch| {
                    measured.push(patch);
                    Ok(())
                })
                .unwrap();
                measured
                    .iter()
                    .flat_map(|m| [m.value, m.moment[0], m.moment[1], m.moment[2]])
                    .map(f64::to_bits)
                    .collect::<Vec<_>>()
            });
            assert_eq!(both[0], both[1], "{bounds:?}");
            patches += both[0].len() / 4 - 7;
        }
        assert!(
            gathered
                .near
                .iter()
                .all(|n| matches!(n.get(), Some(Some(_))))
        );
    }
    assert!(patches > 500, "{patches}");
}

#[test]
fn a_path_beside_a_round_wall_ignores_its_far_side() {
    // A long drum with narrow facets. The search tree returns many of them
    // that are nowhere near the path.
    const SIDES: usize = 128;
    let center = [-6.4, -5.];
    let at = |radius: f64, angle: f64, z: f64| {
        let (sin, cos) = angle.sin_cos();
        [center[0] + radius * cos, center[1] + radius * sin, z]
    };
    let step = std::f64::consts::TAU / SIDES as f64;
    let mut vertices = Vec::new();
    let mut faces = Vec::new();
    for i in 0..SIDES {
        vertices.extend([-20., 25.].map(|z| at(8., step * i as f64, z)));
        let [a, b] = [2 * i, 2 * ((i + 1) % SIDES)];
        faces.extend([[a, b, b + 1], [a, b + 1, a + 1]]);
        if i > 1 {
            faces.extend([[0, a, a - 2], [1, a - 1, a + 1]]);
        }
    }
    let drum = mesh(&vertices, faces, MeshPolicy::TwoSidedSurface, false);
    let section = section(&drum);
    for z in [0., 0.5, 1.] {
        for turn in [-0.056, 0.02, 0.056] {
            let pad = [0.004, 0.004, 1e-9];
            let misses = |from: f64, to: f64| {
                let [start, end] = [at(from, 0.64, z), at(to, 0.64 + turn, z)];
                section.misses_surface(start, end, pad).unwrap()
            };
            assert!(misses(8.2, 8.2) && misses(8.05, 8.05) && misses(7.9, 7.9));
            assert!(!misses(8.2, 7.8) && !misses(7.9, 8.1) && !misses(8., 8.));
        }
    }
}
