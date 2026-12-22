mod time;
use super::*;
use crate::MeshPolicy;
use crate::cut_cell::coordinate;
use std::{array, f64::consts::TAU};

const LIMIT: usize = 64 << 20;

pub(super) fn mesh(vertices: Vec<Point>) -> CollisionMesh {
    CollisionMesh::new(
        vertices,
        vec![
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
        ],
        MeshPolicy::ConvexSolid,
    )
    .unwrap()
}

fn blade(v: usize, angle: f64) -> (GridGeometry, CollisionMesh) {
    let n = 4 * v as u64 / 5;
    let grid = GridGeometry::at_cell_density([n, 3 * v as u64 / 10, n], v as u32, [0.; 3]).unwrap();
    let (s, c) = angle.sin_cos();
    let vertices = (0..8)
        .map(|i| {
            let r = [0.04, 0.24][i & 1];
            let y = [0.02, 0.16][(i >> 1) & 1];
            let a = [-0.025, 0.025][(i >> 2) & 1];
            [0.4 + c * r - s * a, y, 0.4 + s * r + c * a]
        })
        .collect();
    (grid, mesh(vertices))
}

fn pose(v: usize, deg: f64, frame: usize) -> CutCellGeometry {
    at(v, deg, frame as f64)
}

fn at(v: usize, deg: f64, frame: f64) -> CutCellGeometry {
    let t = frame / 240.;
    let angle = 0.5 * deg.to_radians() * (1. - (TAU * t).cos());
    let (grid, mesh) = blade(v, angle);
    CutCellGeometry::from_fragmented_prism(&grid, &mesh, LIMIT)
        .unwrap_or_else(|e| panic!("v={v}, swing={deg}, frame={frame}, angle={angle}: {e:?}"))
}

fn near(actual: f64, expected: f64, tol: f64) {
    assert!(
        (actual - expected).abs() <= tol,
        "{actual:e} vs {expected:e}, tol={tol:e}"
    );
}

// Independent flux and first-moment identities for each fluid component,
// including the two sides of a connected cell's internal opening.
fn check(cut: &CutCellGeometry, geometry: &FragmentGeometry) {
    assert_eq!(cut.geometry(), geometry.geometry());
    for (c, link) in geometry.cells().iter().zip(geometry.links()) {
        assert_eq!(c.cell, link.cell);
        assert_eq!(c.parts, 2);
        assert_eq!(link.parts, [0, 1]);
        assert!(link.distance_m > 0.);
        near(c.volume_m3.iter().sum(), cut.fluid_volumes()[c.cell], 1e-18);
        if c.is_split {
            assert_eq!(link.area_m2, 0.);
            assert!(c.volume_m3[..c.parts].iter().all(|v| *v > 0.));
        }
        for (part, &v) in c.volume_m3[..c.parts].iter().enumerate() {
            let owner = FragmentOwner { cell: c.cell, part };
            let n = [0.8, -0.35, 0.6];
            let k = (0..3).map(|d| n[d] * c.centroid_m[part][d]).sum::<f64>();
            let upper = geometry.plane_volume_m3(c.cell, part, n, k).unwrap();
            let lower = geometry
                .plane_volume_m3(c.cell, part, n.map(|x| -x), -k)
                .unwrap();
            near(upper + lower, v, 1e-16);
            let mut integral = [0.; 3];
            let mut moments = [[0.; 3]; 3];
            let mut add = |normal: Point, q: Point| {
                for d in 0..3 {
                    integral[d] += normal[d];
                    for j in 0..3 {
                        moments[d][j] += normal[d] * (q[j] - c.centroid_m[part][j]);
                    }
                }
            };
            for f in geometry.faces() {
                let sign = if f.low == owner {
                    1.
                } else if f.high == owner {
                    -1.
                } else {
                    continue;
                };
                let n = array::from_fn(|d| {
                    if f.axis.index() == d {
                        sign * f.area_m2
                    } else {
                        0.
                    }
                });
                if v == 0. {
                    assert_eq!(f.area_m2, 0.);
                }
                add(n, f.centroid_m);
            }
            add(
                array::from_fn(|d| {
                    f64::from(link.axis.index() == d)
                        * link.area_m2
                        * if part == 0 { 1. } else { -1. }
                }),
                link.centroid_m,
            );
            for f in geometry.walls().iter().filter(|w| w.owner == owner) {
                assert!(v > 0.);
                add(f.area_vector_m2.map(|a| -a), f.centroid_m);
            }
            for d in 0..3 {
                near(integral[d], 0., 1e-15);
                for (j, &moment) in moments[d].iter().enumerate() {
                    near(moment, if d == j { v } else { 0. }, 1e-16);
                }
            }
        }
    }
    for f in geometry.faces() {
        let a: f64 = geometry
            .faces()
            .iter()
            .filter(|g| g.axis == f.axis && g.face == f.face)
            .map(|g| g.area_m2)
            .sum();
        near(a, cut.open_areas(f.axis)[f.face], 1e-18);
    }
}

#[test]
fn first_disconnected_blade_corner_preserves_two_independent_controls() {
    let cut = pose(60, 90., 20);
    assert!(cut.is_fragmented());
    assert!(cut.has_split_cells());
    assert!(matches!(
        CutCellGeometry::from_closed_mesh(cut.geometry(), cut.source_mesh(), LIMIT),
        Err(Error::UnresolvedCell { cell: 22598 })
    ));
    let layout = FragmentLayout::new(&[&cut], LIMIT).unwrap();
    let g = layout.at(&cut, LIMIT).unwrap();
    assert_eq!(g.cells().len(), 7);
    check(&cut, &g);
    let c = &g.cells()[0];
    assert_eq!(coordinate(g.geometry().counts(), c.cell), [38, 2, 26]);
    // Independently integrate the two half-planes of a rotated box at
    // x=38..39 and z=26..27. The small opening is a right triangle.
    let (s, cosa) = (0.25 * std::f64::consts::PI * (1. - (TAU / 12.).cos())).sin_cos();
    let small_side = (3. * cosa - 1.5) / s - 14.;
    let a = 0.5 * small_side * small_side * s / cosa;
    let b = 15. - (14.4 - 2.5 * s) / cosa;
    near(c.volume_m3[0], a / 60f64.powi(3), 1e-18);
    near(c.volume_m3[1], b / 60f64.powi(3), 1e-18);
}

#[test]
fn stable_slots_for_opening_closing_and_embedded_dividers() {
    for (v, swing, t) in [
        (60, 90., 19),
        (60, 90., 20),
        (60, 31., 72),
        (30, 31., 72),
        (50, 30., 51),
    ] {
        let a = pose(v, swing, t);
        let b = pose(v, swing, t + 1);
        let layout = FragmentLayout::new(&[&a, &b], LIMIT).unwrap();
        let start = layout.at(&a, LIMIT).unwrap();
        let end = layout.at(&b, LIMIT).unwrap();
        assert!(start.matches_pose(&a));
        assert!(!start.matches_pose(&b));
        assert!(end.matches_pose(&b));
        check(&a, &start);
        check(&b, &end);
        assert!(!start.cells().is_empty());
        assert!(
            start
                .cells()
                .iter()
                .map(|c| c.cell)
                .eq(end.cells().iter().map(|c| c.cell))
        );
        let owner = |f: &FragmentFace| (f.axis, f.face, f.low, f.high);
        assert!(
            start
                .faces()
                .iter()
                .map(owner)
                .eq(end.faces().iter().map(owner))
        );
    }
}

#[test]
fn a_wedge_that_changes_walls_requires_an_intermediate_pose() {
    let a = pose(30, 120., 58);
    let b = pose(30, 120., 59);
    assert_eq!(
        FragmentLayout::new(&[&a, &b], LIMIT),
        Err(Error::UnresolvedCell { cell: 3711 })
    );
    let middle = at(30, 120., 58.5);
    for ends in [[&a, &middle], [&middle, &b]] {
        let layout = FragmentLayout::new(&ends, LIMIT).unwrap();
        for c in ends {
            check(c, &layout.at(c, LIMIT).unwrap());
        }
    }
}

fn interval(
    v: usize,
    deg: f64,
    frame: f64,
    duration: f64,
    a: &CutCellGeometry,
    b: &CutCellGeometry,
) {
    let layout = match FragmentLayout::new(&[a, b], LIMIT) {
        Ok(layout) => layout,
        Err(Error::UnresolvedCell { .. }) if duration > 0.0625 => {
            let mid = frame + duration / 2.;
            let middle = at(v, deg, mid);
            interval(v, deg, frame, duration / 2., a, &middle);
            interval(v, deg, mid, duration / 2., &middle, b);
            return;
        }
        Err(e) => panic!("v={v}, swing={deg}, frame={frame}: {e:?}"),
    };
    time::check_interval(deg, frame, duration, a, b, &layout);
    for cut in [a, b] {
        let g = layout
            .at(cut, LIMIT)
            .unwrap_or_else(|e| panic!("v={v}, swing={deg}, frame={frame}: {e:?}"));
        check(cut, &g);
        for c in g.cells() {
            let y = coordinate(cut.geometry().counts(), c.cell)[1];
            for part in 0..2 {
                let water = g
                    .plane_volume_m3(c.cell, part, [0., 1., 0.], 0.095)
                    .unwrap();
                near(
                    water,
                    c.volume_m3[part] * (0.095 * v as f64 - y as f64).clamp(0., 1.),
                    1e-16,
                );
            }
        }
    }
}

#[test]
#[ignore = "extended release sweep over all poses of the live blade"]
fn scan_fragmented_blade() {
    for v in [30, 60] {
        for degrees in 30..=120 {
            let swing = degrees as f64;
            let mut a = pose(v, swing, 0);
            for t in 1..=120 {
                let b = pose(v, swing, t);
                interval(v, swing, t as f64 - 1., 1., &a, &b);
                a = b;
            }
        }
    }
}

pub(super) fn box_prism(grid: &GridGeometry, lo: Point, hi: Point) -> CollisionMesh {
    mesh(
        (0..8)
            .map(|i| {
                array::from_fn(|d| {
                    grid.origin()[d]
                        + grid.spacing()[d] * if i & (1 << d) == 0 { lo[d] } else { hi[d] }
                })
            })
            .collect(),
    )
}

#[test]
fn diagonal_plic_and_clipped_slabs_are_exact_in_a_thin_cut_on_a_stretched_grid() {
    let grid = GridGeometry::new([8; 3], [0.25, 0.125, 0.5], [-1., -2., 3.]).unwrap();
    for axis in [Axis::X, Axis::Z] {
        let d = axis.index();
        let mut lo = [2.; 3];
        let mut hi = [6.; 3];
        lo[d] = 2.25;
        hi[d] = 2.75;
        let body = box_prism(&grid, lo, hi);
        let cut = CutCellGeometry::from_fragmented_prism(&grid, &body, LIMIT).unwrap();
        let layout = FragmentLayout::new(&[&cut], LIMIT).unwrap();
        let g = layout.at(&cut, LIMIT).unwrap();
        check(&cut, &g);
        let cell = grid.cell_index([2; 3]).unwrap();
        let h = grid.spacing();
        for part in 0..2 {
            let mut anchor = grid.origin();
            let mut n = [0.; 3];
            for j in 0..3 {
                anchor[j] += h[j] * (2. + if d == j && part == 1 { 0.75 } else { 0. });
                n[j] = if j == d { 4. / h[j] } else { 1. / h[j] };
            }
            let k = 1. + (0..3).map(|j| anchor[j] * n[j]).sum::<f64>();
            let v = 0.25 * grid.cell_volume();
            // In rescaled part coordinates the liquid is a standard unit
            // simplex. Removing y>1/2 removes a similar simplex of side 1/2.
            near(
                g.plane_volume_m3(cell, part, n, k).unwrap() / v,
                1. / 6.,
                1e-13,
            );
            near(
                g.plane_volume_m3(cell, part, n.map(|x| -x), -k).unwrap() / v,
                5. / 6.,
                1e-13,
            );
            for sign in [-1., 1.] {
                let second = ([0., sign, 0.], sign * (anchor[1] + h[1] * 0.5));
                let expected = if sign > 0. { 7. / 48. } else { 1. / 48. };
                near(
                    g.clip_volume_m3(cell, part, n, k, Some(second)).unwrap() / v,
                    expected,
                    1e-13,
                );
            }
            assert!(g.clip_volume_m3(cell, part, n, k, Some((n, k))).is_err());
            assert!(g.plane_volume_m3(cell, part, [0.; 3], k).is_err());
            assert!(g.plane_volume_m3(cell, part, n, f64::NAN).is_err());
        }
        assert!(g.plane_volume_m3(cell, 2, [0., 1., 0.], 0.).is_err());
        assert!(g.plane_volume_m3(0, 0, [0., 1., 0.], 0.).is_err());
    }
}

#[test]
fn unsupported_shapes_and_nonpositive_clearance_fail_closed() {
    let (grid, blade) = blade(30, 0.);
    assert!(matches!(
        CutCellGeometry::from_closed_mesh(&grid, &blade, LIMIT),
        Err(Error::ExteriorClearance)
    ));
    let below = CutCellGeometry::from_fragmented_prism(&grid, &blade, LIMIT).unwrap();
    assert!(below.is_fragmented());
    for (dx, error) in [(0., Error::ExteriorClearance), (0.02, Error::InvalidShell)] {
        let vertices = blade
            .vertices()
            .iter()
            .map(|&[x, y, z]| {
                if dx == 0. {
                    [x, y - 0.02, z]
                } else {
                    [x + y * dx, y, z]
                }
            })
            .collect();
        assert_eq!(
            CutCellGeometry::from_fragmented_prism(&grid, &mesh(vertices), LIMIT),
            Err(error)
        );
    }
    let other = pose(60, 90., 20);
    assert_eq!(
        FragmentLayout::new(&[&below, &other], LIMIT),
        Err(Error::UnsupportedGrid)
    );
    assert_eq!(FragmentLayout::new(&[], LIMIT), Err(Error::InvalidShell));
    let no_splits = pose(60, 90., 0);
    assert!(no_splits.is_fragmented() && !no_splits.has_split_cells());
    let empty = FragmentLayout::new(&[&no_splits], 0).unwrap();
    assert_eq!(empty.at(&no_splits, 0).unwrap().allocated_bytes(), 0);
    assert!(matches!(
        empty.at(&other, LIMIT),
        Err(Error::UnresolvedCell { .. })
    ));
}

#[test]
fn a_diagonal_strip_with_no_cartesian_gap_does_not_collapse_to_one_control() {
    let grid = GridGeometry::new([8; 3], [1.; 3], [0.; 3]).unwrap();
    let prism = mesh(
        (0..8)
            .map(|i| {
                let r = [-2., 2.][i & 1];
                let y = [2., 6.][(i >> 1) & 1];
                let w = [-0.1, 0.1][(i >> 2) & 1];
                [3.5 + r - w, y, 3.5 + r + w]
            })
            .collect(),
    );
    assert!(matches!(
        CutCellGeometry::from_fragmented_prism(&grid, &prism, LIMIT),
        Err(Error::UnresolvedCell { .. })
    ));
}

#[test]
fn translation_parallel_to_the_caps_keeps_an_internal_opening_when_the_sheet_moves_away() {
    let grid = GridGeometry::new([8; 3], [0.125; 3], [0.; 3]).unwrap();
    let cut = |x: f64| {
        CutCellGeometry::from_fragmented_prism(
            &grid,
            &box_prism(&grid, [x, 2., 2.], [x + 0.25, 6., 6.]),
            LIMIT,
        )
        .unwrap()
    };
    let old = cut(2.5);
    let new = cut(3.125);
    let layout = FragmentLayout::new(&[&old, &new], LIMIT).unwrap();
    let a = layout.at(&old, LIMIT).unwrap();
    let b = layout.at(&new, LIMIT).unwrap();
    let cell = grid.cell_index([2, 3, 3]).unwrap();
    let row = a.cells().binary_search_by_key(&cell, |c| c.cell).unwrap();
    assert!(a.cells()[row].is_split);
    assert!(!b.cells()[row].is_split);
    let l = a.links()[row];
    let r = b.links()[row];
    assert_eq!(l.area_m2, 0.);
    near(r.area_m2, 0.125_f64.powi(2), 1e-15);
    near(r.centroid_m[0], 2.625 * 0.125, 1e-15);
    assert_eq!(r.axis, Axis::X);
    assert_eq!(l.axis, r.axis);
    near(r.distance_m, 0.0625, 1e-15);
    check(&old, &a);
    check(&new, &b);
}

#[test]
fn fragment_buffers_have_independent_exact_memory_limits() {
    let a = pose(60, 90., 19);
    let b = pose(60, 90., 20);
    let required = b.construction_bytes();
    let limit = required - 1;
    assert_eq!(
        CutCellGeometry::from_fragmented_prism(b.geometry(), b.source_mesh(), limit),
        Err(Error::BufferLimit { required, limit })
    );
    assert_eq!(
        CutCellGeometry::from_fragmented_prism(b.geometry(), b.source_mesh(), required).unwrap(),
        b
    );
    let poses = [&a, &b];
    let layout = FragmentLayout::new(&poses, LIMIT).unwrap();
    let required = layout.allocated_bytes();
    let limit = required - 1;
    assert_eq!(
        FragmentLayout::new(&poses, limit),
        Err(Error::BufferLimit { required, limit })
    );
    assert_eq!(FragmentLayout::new(&poses, required).unwrap(), layout);
    for cut in poses {
        let geometry = layout.at(cut, LIMIT).unwrap();
        let required = geometry.allocated_bytes();
        let limit = required - 1;
        assert_eq!(
            layout.at(cut, limit),
            Err(Error::BufferLimit { required, limit })
        );
        assert_eq!(layout.at(cut, required).unwrap(), geometry);
    }
}
