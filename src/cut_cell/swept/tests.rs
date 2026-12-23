use super::*;
use crate::{CollisionMesh, MeshPolicy};

mod reference;
mod sets;

const LIMIT: usize = 32 << 20;
const ZERO: Point = [0.; 3];
const H: Point = [0.125, 0.0625, 0.09375];

fn grid(n: u64, h: Point) -> GridGeometry {
    GridGeometry::new([n; 3], h, [-0.75, 0.25, -0.125]).unwrap()
}

struct Body {
    vertices: Vec<Point>,
    faces: Vec<Cell>,
    policy: MeshPolicy,
}

fn cuboid(lo: Point, hi: Point) -> Body {
    let vertices = (0..8)
        .map(|i| array::from_fn(|d| if i >> d & 1 == 0 { lo[d] } else { hi[d] }))
        .collect();
    let faces = vec![
        [0, 4, 6],
        [0, 6, 2],
        [1, 3, 7],
        [1, 7, 5],
        [0, 1, 5],
        [0, 5, 4],
        [2, 6, 7],
        [2, 7, 3],
        [0, 2, 3],
        [0, 3, 1],
        [4, 5, 7],
        [4, 7, 6],
    ];
    Body {
        vertices,
        faces,
        policy: MeshPolicy::ConvexSolid,
    }
}

fn bracket() -> Body {
    let source = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/examples/scenes/cut-bracket.obj"
    ));
    let mut vertices = Vec::new();
    let mut faces = Vec::new();
    for line in source.lines() {
        let mut fields = line.split_whitespace();
        match fields.next() {
            Some("v") => vertices.push(array::from_fn(|_| {
                fields.next().unwrap().parse::<f64>().unwrap() * 16.
            })),
            Some("f") => faces.push(array::from_fn(|_| {
                fields.next().unwrap().parse::<usize>().unwrap() - 1
            })),
            _ => {}
        }
    }
    Body {
        vertices,
        faces,
        policy: MeshPolicy::TwoSidedSurface,
    }
}

fn world(g: &GridGeometry, p: Point) -> Point {
    array::from_fn(|d| g.origin()[d] + g.spacing()[d] * p[d])
}

// Direct rotation matrix in world coordinates, independent of swept
// triangle coefficients and their interpolation in lattice coordinates.
fn rotate(q: Point, w: Point, t: f64) -> Point {
    let angle = w.iter().map(|x| x * x).sum::<f64>().sqrt();
    if angle == 0. {
        return q;
    }
    let u = w.map(|v| v / angle);
    let (s, c) = (t * angle).sin_cos();
    let dot = (0..3).map(|d| u[d] * q[d]).sum::<f64>();
    array::from_fn(|d| {
        let e = (d + 1) % 3;
        let f = (d + 2) % 3;
        q[d] * c + u[d] * dot * (1. - c) + s * (u[e] * q[f] - u[f] * q[e])
    })
}

struct Case {
    start: CutCellGeometry,
    end: CutCellGeometry,
    pivot: Point,
    shift: Point,
    angle: Point,
}

impl Case {
    fn new(g: &GridGeometry, body: &Body, shift: Point, angle: Point) -> Self {
        let pivot = world(g, g.counts().map(|n| n as f64 * 0.5));
        let shift: Point = array::from_fn(|d| shift[d] * g.spacing()[d]);
        let pose = |t: f64| {
            let vertices = body
                .vertices
                .iter()
                .map(|&p| {
                    let x = world(g, p);
                    let r = rotate(array::from_fn(|d| x[d] - pivot[d]), angle, t);
                    array::from_fn(|d| pivot[d] + t * shift[d] + r[d])
                })
                .collect();
            let mesh = CollisionMesh::new(vertices, body.faces.clone(), body.policy).unwrap();
            CutCellGeometry::from_closed_mesh(g, &mesh, LIMIT).unwrap()
        };
        Self {
            start: pose(0.),
            end: pose(1.),
            pivot,
            shift,
            angle,
        }
    }

    fn build(
        &self,
        limit: usize,
        cancel: impl FnMut() -> bool,
    ) -> std::result::Result<MeshSweep, Error> {
        MeshSweep::new(
            &self.start,
            &self.end,
            self.pivot,
            self.shift,
            self.angle,
            limit,
            cancel,
        )
    }
    fn sweep(&self) -> MeshSweep {
        self.build(LIMIT, || false).unwrap()
    }
}

fn close(v: f64, w: f64) {
    assert!((v - w).abs() < 2e-12, "{v:.16e} vs {w:.16e}");
}

#[test]
fn late_opening_and_early_closing_are_resolved_on_each_axis() {
    let g = grid(8, H);
    for axis in Axis::ALL {
        let d = axis.index();
        let e = (d + 1) % 3;
        let mut lo = [2.375; 3];
        let mut hi = [5.625; 3];
        lo[d] = 1.625;
        hi[d] = 4.625;
        let mut delta = ZERO;
        delta[d] = 0.4;
        let test = Case::new(&g, &cuboid(lo, hi), delta, ZERO);
        let forward = test.sweep();
        let reverse = MeshSweep::new(
            &test.end,
            &test.start,
            test.pivot,
            test.shift.map(|x| -x),
            ZERO,
            LIMIT,
            || false,
        )
        .unwrap();
        let area = g.cell_volume() / H[d];
        let mut p = [3; 3];
        p[d] = 2;
        // Plane 2 opens only after 15/16 of the interval. At the
        // neighbouring aperture a strip is open throughout the step.
        for edge in [false, true] {
            if edge {
                p[e] = 2;
            }
            let index = g.face_unchecked(axis, p);
            let a = forward.face(axis, index).unwrap();
            let b = reverse.face(axis, index).unwrap();
            let height = if edge { 0.375 } else { 0. };
            let width = 1. / 16. + height * 15. / 16.;
            let expected_time = (31. / 32. / 16. + height * (15. / 16.) * (15. / 32.)) / width;
            let center = 0.5 * (1. / 16. + height * height * 15. / 16.) / width;
            close(a.area_m2 / area, width);
            close(a.time_fraction, expected_time);
            close(
                (a.centroid_m[e] - g.origin()[e]) / H[e] - p[e] as f64,
                center,
            );
            close(b.area_m2 / area, width);
            close(b.time_fraction, 1. - expected_time);
            close(b.centroid_m[e], a.centroid_m[e]);
        }
    }
}

#[test]
fn fully_open_endpoints_can_hide_a_blocked_part_of_the_interval() {
    let g = grid(8, H);
    let speed = 0.3125;
    let body = cuboid(
        [3. - 0.75 * speed, 4. + 0.25 * speed, 2.25],
        [5.625, 6.375, 5.75],
    );
    let test = Case::new(&g, &body, [speed, -speed, 0.], ZERO);
    let f = g.face_unchecked(Axis::X, [3, 3, 3]);
    let full = H[1] * H[2];
    assert_eq!(test.start.open_areas(Axis::X)[f], full);
    assert_eq!(test.end.open_areas(Axis::X)[f], full);
    let sweep = test.sweep();
    assert!(sweep.has_transient_blocking());
    let a = sweep.face(Axis::X, f).unwrap();
    // A blocked strip grows at speed v between t=1/4 and 3/4.
    let blocked = speed / 8.;
    close(a.area_m2 / full, 1. - blocked);
    close(a.time_fraction, (0.5 - blocked * 7. / 12.) / (1. - blocked));
}

#[test]
fn a_short_lived_edge_absent_from_both_poses_requires_subdivision() {
    let g = grid(8, [1.; 3]);
    let mut body = cuboid([2.75, 3.002, 2.5], [5.25, 4.998, 5.5]);
    for x in &mut body.vertices {
        *x = rotate(x.map(|v| v - 4.), [0., 0., -0.1], 1.).map(|v| v + 4.);
    }
    let test = Case::new(&g, &body, ZERO, [0., 0., 0.2]);
    let f = g.face_unchecked(Axis::X, [4, 3, 3]);
    assert_eq!(test.start.open_areas(Axis::X)[f], 0.);
    assert_eq!(test.end.open_areas(Axis::X)[f], 0.);
    assert!(matches!(
        test.build(LIMIT, || false),
        Err(Error::MovingGeometry(Invalid::UnresolvedCell { .. }))
    ));
}

#[test]
fn grazing_an_aligned_wall_is_reversible_even_at_zero_normal_speed() {
    let g = grid(8, [1.; 3]);
    let body = cuboid([2.; 3], [6.; 3]);
    let angle = 0.09;
    // Tangential translation and rotation cancel at a corner. The
    // edge-plane contact contains the cubic remainder sin(x) - x.
    let test = Case::new(&g, &body, [0., 2. * angle, 0.], [0., 0., angle]);
    let forward = test.sweep();
    let reverse = MeshSweep::new(
        &test.end,
        &test.start,
        array::from_fn(|d| test.pivot[d] + test.shift[d]),
        test.shift.map(|v| -v),
        test.angle.map(|v| -v),
        LIMIT,
        || false,
    )
    .unwrap();
    for axis in Axis::ALL {
        for index in 0..g.face_len(axis) {
            let a = forward.face(axis, index).unwrap();
            let b = reverse.face(axis, index).unwrap();
            close(a.area_m2, b.area_m2);
            close(
                a.area_m2 * a.time_fraction,
                b.area_m2 * (1. - b.time_fraction),
            );
            for d in 0..3 {
                close(a.area_m2 * a.centroid_m[d], b.area_m2 * b.centroid_m[d]);
            }
        }
    }
}

#[test]
fn sparse_sweep_admits_the_measured_peak_and_checks_identity_and_cancellation() {
    let g = grid(8, [1.; 3]);
    let body = cuboid([2.25, 2.875, 2.25], [5.75, 5.125, 5.75]);
    let mut test = Case::new(&g, &body, ZERO, [0., 0., 0.19]);
    let sweep = test.sweep();
    let peak = sweep.construction_bytes();
    assert!(sweep.allocated_bytes() > 0 && peak > sweep.allocated_bytes());
    assert_eq!(
        test.build(peak, || false).unwrap().construction_bytes(),
        peak
    );
    assert!(
        matches!(test.build(peak-1,||false),Err(Error::BufferLimit{required,limit}) if required==peak&&limit==peak-1)
    );
    let mut polls = 0;
    assert!(matches!(
        test.build(peak, || {
            polls += 1;
            polls == 5
        }),
        Err(Error::Cancelled)
    ));
    assert_eq!(
        sweep.face(Axis::X, g.face_len(Axis::X)),
        Err(Invalid::UnsupportedGrid)
    );
    test.shift[0] = 0.01;
    assert!(matches!(
        test.build(peak, || false),
        Err(Error::MovingGeometry(Invalid::InvalidShell))
    ));
    test.shift[0] = f64::NAN;
    assert!(matches!(
        test.build(peak, || false),
        Err(Error::MovingGeometry(Invalid::InsufficientPrecision))
    ));
}
