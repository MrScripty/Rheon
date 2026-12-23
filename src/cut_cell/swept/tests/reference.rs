//! Independent oracle. Transform a unit face back into the stationary
//! box coordinates. Clip that square against six moving half-planes and
//! integrate its area and first moments by adaptive Simpson quadrature.
//! The bracket's solid is the outer box minus a square notch.
use super::*;

type Bounds = [Point; 2];
type Uv = [f64; 2];

fn clip(poly: &mut Vec<Uv>, [a, b, c]: Point) {
    let Some(mut start) = poly.last().copied() else {
        return;
    };
    let eval = |[x, y]: Uv| a * x + b * y - c;
    let mut previous = eval(start);
    for end in std::mem::take(poly) {
        let distance = eval(end);
        if (previous > 0.) != (distance > 0.) {
            let ratio = previous / (previous - distance);
            poly.push(array::from_fn(|d| start[d] + ratio * (end[d] - start[d])));
        }
        if distance <= 0. {
            poly.push(end);
        }
        previous = distance;
        start = end;
    }
}

struct Window<'a> {
    test: &'a Case,
    center: Point,
    axes: [Point; 2],
    boxes: &'a [Bounds],
}

impl Window<'_> {
    fn instantaneous(&self, t: f64) -> Moment {
        let Case {
            pivot,
            shift,
            angle,
            ..
        } = self.test;
        let q = rotate(
            array::from_fn(|d| self.center[d] - pivot[d] - t * shift[d]),
            *angle,
            -t,
        );
        let [u, v] = self.axes.map(|axis| rotate(axis, *angle, -t));
        let mut wet = [1., 0., 0., 0.];
        for (i, [lo, hi]) in self.boxes.iter().enumerate() {
            let mut poly = vec![[-0.5, -0.5], [0.5, -0.5], [0.5, 0.5], [-0.5, 0.5]];
            for d in 0..3 {
                let x = q[d] + pivot[d];
                clip(&mut poly, [u[d], v[d], hi[d] - x]);
                clip(&mut poly, [-u[d], -v[d], x - lo[d]]);
            }
            let sign = if i == 0 { -1. } else { 1. };
            for (a, b) in poly.iter().zip(poly.iter().cycle().skip(1)) {
                let cross = sign * (a[0] * b[1] - a[1] * b[0]);
                wet[0] += cross * 0.5;
                wet[1] += cross * (a[0] + b[0]) / 6.;
                wet[2] += cross * (a[1] + b[1]) / 6.;
            }
        }
        wet[3] = (t - 0.5) * wet[0];
        wet
    }

    fn simpson(&self, [a, b]: Uv, [x, y, z]: [Moment; 3], depth: u32) -> Moment {
        let mid = 0.5 * (a + b);
        let u = self.instantaneous(0.5 * (a + mid));
        let v = self.instantaneous(0.5 * (mid + b));
        let whole: Moment = array::from_fn(|d| (x[d] + 4. * y[d] + z[d]) * (b - a) / 6.);
        let half: Moment =
            array::from_fn(|d| (x[d] + 4. * u[d] + 2. * y[d] + 4. * v[d] + z[d]) * (b - a) / 12.);
        if (0..4).all(|d| (whole[d] - half[d]).abs() < 1e-11 * (b - a) + 1e-15) {
            return array::from_fn(|d| half[d] + (half[d] - whole[d]) / 15.);
        }
        assert!(depth < 26);
        let left = self.simpson([a, mid], [x, u, y], depth + 1);
        let right = self.simpson([mid, b], [y, v, z], depth + 1);
        array::from_fn(|d| left[d] + right[d])
    }

    fn integrate(&self) -> Moment {
        let mut result = [0.; 4];
        for i in 0..8 {
            let a = i as f64 / 8.;
            let b = (i + 1) as f64 / 8.;
            let samples = [a, 0.5 * (a + b), b].map(|s| self.instantaneous(s));
            let sub = self.simpson([a, b], samples, 0);
            for d in 0..4 {
                result[d] += sub[d];
            }
        }
        result
    }
}

fn compare(test: &Case, boxes: &[Bounds]) {
    compare_partial(test, boxes, &test.sweep());
}

pub(super) fn compare_partial(test: &Case, boxes: &[Bounds], sweep: &MeshSweep) {
    let g = test.start.geometry();
    let h = g.spacing();
    let mut error = [0f64; 4];
    let mut count = [0usize; 3];
    for axis in Axis::ALL {
        let d = axis.index();
        let e = (d + 1) % 3;
        let f = (d + 2) % 3;
        for i in 0..g.face_len(axis) {
            let x = sweep.face(axis, i).unwrap();
            let area = x.area_m2 / (h[e] * h[f]);
            if area == 0. || area == 1. {
                continue;
            }
            count[d] += 1;
            let p = crate::cut_cell::coordinate(g.face_counts(axis), i);
            let center = g.face_position(axis, p).unwrap();
            let axes = [e, f].map(|k| array::from_fn(|j| if k == j { h[j] } else { 0. }));
            let reference = Window {
                test,
                center,
                axes,
                boxes,
            }
            .integrate();
            let actual = [
                area,
                area * (x.centroid_m[e] - center[e]) / h[e],
                area * (x.centroid_m[f] - center[f]) / h[f],
                area * (x.time_fraction - 0.5),
            ];
            for j in 0..4 {
                error[j] = error[j].max((reference[j] - actual[j]).abs());
            }
        }
    }
    eprintln!("swept partial faces {count:?}, normalized moment errors {error:?}");
    assert!(count.iter().all(|&n| n > 0));
    assert!(error.into_iter().all(|x| x < 1e-11));
}

#[test]
fn rotating_edges_and_translation_about_a_moving_pivot_match_face_sections() {
    for (lo, hi, h, shift, angle) in [
        (
            [2.25, 2.875, 2.25],
            [5.75, 5.125, 5.75],
            [0.125; 3],
            ZERO,
            [0., 0., 0.19],
        ),
        (
            [2.31, 2.28, 2.39],
            [5.38, 5.61, 5.44],
            H,
            [0.05, -0.04, 0.03],
            [0.024, -0.03, 0.04],
        ),
    ] {
        let g = grid(8, h);
        let test = Case::new(&g, &cuboid(lo, hi), shift, angle);
        compare(&test, &[[world(&g, lo), world(&g, hi)]]);
    }
}

#[test]
fn reentrant_bracket_preserves_the_notch_with_either_winding() {
    let g = grid(16, [1. / 16.; 3]);
    let point = |v: Point| world(&g, v.map(|x| 16. * x));
    let high = point([0.79, 0.79, 0.72]);
    let boxes = [
        [point([0.21, 0.21, 0.28]), high],
        [point([0.42, 0.42, 0.28]), high],
    ];
    let mut body = bracket();
    for _ in 0..2 {
        let test = Case::new(
            &g,
            &body,
            [0.14, -0.09, 0.1],
            [0.2, -0.31, 0.4].map(|x| x / 16.),
        );
        compare(&test, &boxes);
        for indices in &mut body.faces {
            indices.swap(1, 2);
        }
    }
}
