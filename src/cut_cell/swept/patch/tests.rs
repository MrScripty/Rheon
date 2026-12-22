use super::*;
use crate::{Axis, CollisionMesh, GridGeometry, MeshPolicy, cut_cell::swept::Cell};

fn window(axis: Axis, p: Cell, at: f64, lo: Point, hi: Point) -> Patch {
    Patch {
        axis,
        p,
        at,
        lo,
        hi,
    }
}
const ZERO: Point = [0.; 3];
const FULL: Point = [1.; 3];
const H: Point = [0.125, 0.0625, 0.09375];
const O: Point = [-0.75, 0.25, -0.125];
const LIMIT: usize = 32 << 20;

fn world(p: Point) -> Point {
    array::from_fn(|d| O[d] + H[d] * p[d])
}

// Two rings of a prism or frustum, triangulated from their first vertex.
fn rings(
    bottom: &[[f64; 2]],
    top: &[[f64; 2]],
    xform: impl Fn(Point) -> Point,
    reversed: bool,
) -> CollisionMesh {
    let n = bottom.len();
    let mut points = Vec::new();
    for (ring, z) in [(bottom, 2.25), (top, 5.75)] {
        for &[x, y] in ring {
            points.push(xform(world([x, y, z])));
        }
    }
    let mut triangles = Vec::new();
    for i in 1..n - 1 {
        triangles.extend([[0, i + 1, i], [n, n + i, n + i + 1]]);
    }
    for i in 0..n {
        let j = (i + 1) % n;
        triangles.extend([[i, j, j + n], [i, j + n, i + n]]);
    }
    if reversed {
        for tri in &mut triangles {
            tri.swap(1, 2);
        }
    }
    CollisionMesh::new(points, triangles, MeshPolicy::TwoSidedSurface).unwrap()
}

fn pose(
    bottom: &[[f64; 2]],
    top: &[[f64; 2]],
    xform: impl Fn(Point) -> Point,
    reversed: bool,
) -> CutCellGeometry {
    let grid = GridGeometry::new([8; 3], H, O).unwrap();
    let mesh = rings(bottom, top, xform, reversed);
    CutCellGeometry::from_closed_mesh(&grid, &mesh, LIMIT).unwrap()
}

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 3e-12, "{a:.17e} vs {b:.17e}");
}
fn square(lo: f64, hi: f64) -> [[f64; 2]; 4] {
    [[lo, lo], [hi, lo], [hi, hi], [lo, hi]]
}

#[test]
fn an_aligned_wall_is_closed_and_an_empty_subface_has_no_moments() {
    let ring = square(2.25, 5.75);
    let body = pose(&ring, &ring, |p| p, false);
    let mut sweep = PatchSweep::new(&body, &body, BodyMotion::default(), || false).unwrap();
    for axis in Axis::ALL {
        let mut cell = [3; 3];
        for (k, at) in [(2, 0.25), (5, 0.75)] {
            cell[axis.index()] = k;
            let a = sweep
                .patch(window(axis, cell, at, [0.125; 3], [0.75; 3]), || false)
                .unwrap();
            assert_eq!(a.area_m2, 0.);
            assert_eq!(a.time_fraction, 0.5);
            let mut center = [3.4375; 3];
            center[axis.index()] = k as f64 + at;
            assert_eq!(a.centroid_m, world(center));
        }
        let empty = sweep
            .patch(window(axis, cell, 0., [0.75; 3], [0.5; 3]), || false)
            .unwrap();
        assert_eq!(empty.area_m2, 0.);
    }
}

fn motion(delta: Point) -> BodyMotion {
    BodyMotion {
        pivot_m: world([4.; 3]),
        displacement_m: array::from_fn(|d| H[d] * delta[d]),
        rotation_rad: ZERO,
    }
}

fn swept_prism(
    ring: &[[f64; 2]],
    reversed: bool,
    delta: Point,
) -> (CutCellGeometry, CutCellGeometry, BodyMotion) {
    let path = motion(delta);
    let old = pose(ring, ring, |x| x, reversed);
    let new = pose(
        ring,
        ring,
        |x| array::from_fn(|d| x[d] + path.displacement_m[d]),
        reversed,
    );
    (old, new, path)
}

// Mean area, two spatial moments in lattice coordinates and the first
// time moment. Integrate polynomials of degree at most three exactly.
fn cubic(a: f64, b: f64, sample: impl Fn(f64) -> Moment) -> Moment {
    let [l, m, r] = [a, 0.5 * (a + b), b].map(sample);
    array::from_fn(|d| (b - a) * (l[d] + 4. * m[d] + r[d]) / 6.)
}

fn check(a: SweptAperture, axis: Axis, plane: f64, expected: Moment) {
    let d = axis.index();
    let e = (d + 1) % 3;
    let f = (d + 2) % 3;
    let area = a.area_m2 / (H[e] * H[f]);
    let p: Point = array::from_fn(|j| (a.centroid_m[j] - O[j]) / H[j]);
    close(p[d], plane);
    for (v, w) in [area, area * p[e], area * p[f], area * a.time_fraction]
        .into_iter()
        .zip(expected)
    {
        close(v, w);
    }
}

#[test]
fn internal_plane_opens_mid_interval_and_reverses_with_the_same_spatial_moments() {
    let ring = [[2.25, 3.25], [5.75, 3.25], [5.75, 5.75], [2.25, 5.75]];
    let (old, new, path) = swept_prism(&ring, false, [0.5, 0.25, 0.]);
    let mut forward = PatchSweep::new(&old, &new, path, || false).unwrap();
    let mut backward = PatchSweep::new(&new, &old, motion([-0.5, -0.25, 0.]), || false).unwrap();
    for at in [0.5, 0.625, 0.7421875] {
        let crossing = (at - 0.25) / 0.5;
        // The left wall leaves the plane at crossing. Before that
        // instant only y below 3.25+0.25t is open. Afterwards all of
        // [3.125,3.875] × [2.375,2.75] is open.
        let strip = |t: f64, hi: f64| {
            let a = (hi - 3.125) * 0.375;
            [a, a * 0.5 * (hi + 3.125), a * 2.5625, a * t]
        };
        let first = cubic(0., crossing, |t| strip(t, 3.25 + 0.25 * t));
        let last = cubic(crossing, 1., |t| strip(t, 3.875));
        let mut expected = array::from_fn(|d| first[d] + last[d]);
        let read = |s: &mut PatchSweep<'_>| {
            s.patch(
                window(
                    Axis::X,
                    [2, 3, 2],
                    at,
                    [0., 0.125, 0.375],
                    [1., 0.875, 0.75],
                ),
                || false,
            )
            .unwrap()
        };
        check(read(&mut forward), Axis::X, 2. + at, expected);
        expected[3] = expected[0] - expected[3];
        check(read(&mut backward), Axis::X, 2. + at, expected);
    }
}

#[test]
fn signed_rectangular_cuts_reproduce_a_notch_and_a_diagonal_wedge() {
    let bracket = [
        [2.25, 2.25],
        [5.75, 2.25],
        [5.75, 3.5],
        [4.5, 3.5],
        [4.5, 5.75],
        [2.25, 5.75],
    ];
    let octagon = [
        [2.75, 2.25],
        [5.25, 2.25],
        [5.75, 2.75],
        [5.75, 5.25],
        [5.25, 5.75],
        [2.75, 5.75],
        [2.25, 5.25],
        [2.25, 2.75],
    ];
    for reversed in [true, false] {
        let (old, new, path) = swept_prism(&bracket, reversed, [0.125, -0.125, 0.]);
        let mut sweep = PatchSweep::new(&old, &new, path, || false).unwrap();
        let notch = sweep
            .patch(
                window(Axis::Z, [4, 3, 3], 0.75, [0.125; 3], [0.875; 3]),
                || false,
            )
            .unwrap();
        check(
            notch,
            Axis::Z,
            3.75,
            cubic(0., 1., |t| {
                let x = 4.5 + 0.125 * t;
                let y = 3.5 - 0.125 * t;
                let a = (4.875 - x) * (3.875 - y);
                [a, a * (4.875 + x) * 0.5, a * (3.875 + y) * 0.5, t * a]
            }),
        );

        let (old, new, path) = swept_prism(&octagon, reversed, [0.0625, 0.0625, 0.]);
        let mut sweep = PatchSweep::new(&old, &new, path, || false).unwrap();
        let wedge = sweep
            .patch(
                window(Axis::Z, [5, 5, 4], 0., [0.125; 3], [0.625; 3]),
                || false,
            )
            .unwrap();
        // The wet right triangle is above x+y = 11 + t/8.
        check(
            wedge,
            Axis::Z,
            4.,
            cubic(0., 1., |t| {
                let leg = 0.25 - 0.125 * t;
                let a = 0.5 * leg * leg;
                let x = 5.625 - leg / 3.;
                [a, a * x, a * x, t * a]
            }),
        );
    }
}

#[test]
fn invalid_geometry_cancellation_and_work_exhaustion_are_explicit() {
    let (old, new, path) = swept_prism(&square(2.25, 5.75), false, [0.25, 0., 0.]);
    assert!(matches!(
        PatchSweep::new(&old, &old, path, || false),
        Err(Error::MovingGeometry(Invalid::InvalidShell))
    ));
    assert!(matches!(
        PatchSweep::new(&old, &new, path, || true),
        Err(Error::Cancelled)
    ));
    let mut sweep = PatchSweep::new(&old, &new, path, || false).unwrap();
    for (p, at, lo) in [
        ([8, 0, 0], 0.5, ZERO),
        ([0, 0, 8], 0., ZERO),
        ([2; 3], f64::NAN, ZERO),
        ([2; 3], 0., [-0.25; 3]),
    ] {
        assert!(matches!(
            sweep.patch(window(Axis::X, p, at, lo, FULL), || false),
            Err(Error::MovingGeometry(Invalid::UnsupportedGrid))
        ));
    }
    let mut polls = 0;
    let err = sweep.patch(window(Axis::X, [2; 3], 0.5, ZERO, FULL), || {
        polls += 1;
        polls == 2
    });
    assert_eq!(err, Err(Error::Cancelled));
    let read = |s: &mut PatchSweep<'_>| s.patch(window(Axis::X, [2; 3], 0.5, ZERO, FULL), || false);
    let reference = read(&mut PatchSweep::new(&old, &new, path, || false).unwrap()).unwrap();
    assert_eq!(read(&mut sweep).unwrap(), reference);
    sweep.remaining = 1;
    assert_eq!(
        read(&mut sweep),
        Err(Error::MovingGeometry(Invalid::RasterizationLimit))
    );
}

mod phase;
mod rotation;
mod sets;
mod split;
