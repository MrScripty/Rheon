use super::*;
use crate::{
    CutCellGeometry, GridGeometry,
    cut_cell::fragments::tests::{box_prism, mesh},
};

const LIMIT: usize = 64 << 20;

fn check(
    sweep: &ApertureSweep,
    axis: Axis,
    p: [usize; 3],
    plane: AperturePlane,
    [portion, wet]: [f64; 2],
) {
    let grid = sweep.grid();
    let face = grid.face_index(axis, p).unwrap();
    let window = sweep.cartesian(axis, face).unwrap();
    let unit = grid.cell_volume() / grid.spacing()[axis.index()];
    let [selected, total] = sweep.phase_window(window, plane).unwrap().map(|a| a / unit);
    let other = AperturePlane {
        n: plane.n.map(|v| -v),
        k: -plane.k,
        ..plane
    };
    let [complement, volume] = sweep.phase_window(window, other).unwrap().map(|a| a / unit);
    let base = sweep.face(axis, face).unwrap().area_m2 / unit;
    for (got, want) in [
        (selected, portion),
        (complement, wet - portion),
        (volume, wet),
        (total, wet),
        (base, wet),
    ] {
        assert!(
            (got - want).abs() < 2e-12,
            "{axis:?} {plane:?}, got {got} expected {want}"
        );
    }
}

#[test]
fn a_moving_water_line_cannot_outrun_a_faster_rising_solid() {
    let grid = GridGeometry::new([8; 3], [0.25, 0.125, 0.5], [-1., -2., 3.]).unwrap();
    let cut = |y| {
        CutCellGeometry::from_fragmented_prism(
            &grid,
            &box_prism(&grid, [2., y - 1., 2.], [6., y, 6.]),
            LIMIT,
        )
        .unwrap()
    };
    let a = cut(3.25);
    let b = cut(3.375);
    let sweep = ApertureSweep::new(&a, &b, [0.; 3], [0., 0.125 * 0.125, 0.], 0.).unwrap();
    for axis in [Axis::X, Axis::Z] {
        for (k, speed, selected) in [
            (0.25, 0.125, 0.),
            (0.25, 0.0625, 0.),
            (0.125, 0.375, 0.03125),
        ] {
            let plane = AperturePlane {
                n: [0., 1., 0.],
                k,
                travel: [0., speed, 0.],
                at: 1.,
            };
            check(&sweep, axis, [3; 3], plane, [selected, 0.6875]);
        }
    }
}

// Integral of max(x + vt, 0)^2. The positive-part square is the
// unrestricted triangular area at a corner, up to a constant scale.
fn square(x: f64, v: f64) -> f64 {
    let y = x + v;
    if x.min(y) >= 0. {
        (x * x + x * y + y * y) / 3.
    } else if x.max(y) <= 0. {
        0.
    } else {
        x.max(y).powi(3) / (3. * v.abs())
    }
}

#[test]
fn crossing_an_oblique_front_with_two_moving_edges_has_a_cubic_primitive() {
    let h = [0.25, 0.125, 0.5];
    let grid = GridGeometry::new([8; 3], h, [-1., -2., 3.]).unwrap();
    for axis in Axis::ALL {
        let d = axis.index();
        let i = (d + 1) % 3;
        let j = (d + 2) % 3;
        let mut shift = [0.; 3];
        shift[i] = 0.375;
        shift[j] = -0.25;
        let cut = |t: f64| {
            let lo = array::from_fn(|a| 2. + shift[a] * t);
            let mut hi = [6.; 3];
            hi[i] = 3.25 + shift[i] * t;
            hi[j] = 3.75 + shift[j] * t;
            CutCellGeometry::from_fragmented_prism(&grid, &box_prism(&grid, lo, hi), LIMIT).unwrap()
        };
        let sweep = ApertureSweep::new(
            &cut(0.),
            &cut(1.),
            [0.; 3],
            array::from_fn(|a| shift[a] * h[a]),
            0.,
        )
        .unwrap();
        for (k, rate) in [
            (0.76, -0.35),
            (0.42, 0.4),
            (0.77, 0.),
            (1.3, -0.4),
            (0.02, -0.48),
        ] {
            let mut n = [1.; 3];
            n[i] = 0.6;
            n[j] = 0.875;
            let mut travel = [0.; 3];
            travel[d] = rate;
            let plane = AperturePlane {
                n,
                k: k + 1.,
                travel,
                at: 1.,
            };
            let rectangle = |x0: f64, y0: f64, dx: f64, dy: f64| {
                (square(k, rate)
                    - square(k - n[i] * x0, rate - n[i] * dx)
                    - square(k - n[j] * y0, rate - n[j] * dy)
                    + square(k - n[i] * x0 - n[j] * y0, rate - n[i] * dx - n[j] * dy))
                    / (2. * n[i] * n[j])
            };
            let selected = rectangle(1., 1., 0., 0.) - rectangle(0.25, 0.75, shift[i], shift[j]);
            let wet = 1.
                - (0.25 * 0.75
                    + 0.5 * (0.25 * shift[j] + 0.75 * shift[i])
                    + shift[i] * shift[j] / 3.);
            check(&sweep, axis, [3; 3], plane, [selected, wet]);
        }
    }
}

#[test]
fn moving_line_and_rotating_edge_bound_an_exact_log_cosine_wedge() {
    let grid = GridGeometry::new([8; 3], [1.; 3], [0.; 3]).unwrap();
    let pivot = [3.5, 4., 3.5];
    let angle = 0.25;
    let shift = 0.1875;
    let cut = |t: f64| {
        let (s, c) = (angle * t).sin_cos();
        let points = (0..8)
            .map(|i| {
                let x = [-1.5, 1.5][i & 1];
                let z = [-1.25, 0.][i >> 2];
                [
                    pivot[0] + c * x + s * z,
                    [2., 6.][(i >> 1) & 1],
                    pivot[2] + c * z - s * x + shift * t,
                ]
            })
            .collect();
        CutCellGeometry::from_fragmented_prism(&grid, &mesh(points), LIMIT).unwrap()
    };
    let sweep = ApertureSweep::new(&cut(0.), &cut(1.), pivot, [0., 0., shift], angle).unwrap();
    let plane = AperturePlane {
        n: [0., 0., 1.],
        k: 0.5,
        travel: [0., 0., shift],
        at: 0.,
    };
    // z_wall = 0.5 + shift*t − (x − 0.5) tan(angle*t).
    let integral = -angle.cos().ln() / angle;
    let wet = 0.5 - 0.5 * shift;
    check(&sweep, Axis::Y, [3, 4, 3], plane, [integral / 8., wet]);
    check(
        &sweep,
        Axis::X,
        [4, 3, 3],
        plane,
        [integral / 2., wet + integral / 2.],
    );
}
