use super::*;
use std::f64::consts::{FRAC_PI_4, SQRT_2};

#[test]
fn a_late_opening_integrates_only_after_contact_and_reverses_in_time() {
    let grid = GridGeometry::new([8; 3], [0.25, 0.125, 0.5], [-1., -2., 3.]).unwrap();
    let h = grid.spacing();
    for axis in Axis::ALL {
        let d = axis.index();
        let body = |x| {
            let mut lo = [2.; 3];
            let mut hi = [6.; 3];
            lo[d] = x;
            hi[d] = x + 3.;
            CutCellGeometry::from_fragmented_prism(&grid, &box_prism(&grid, lo, hi), LIMIT).unwrap()
        };
        let old = body(2.625);
        let new = body(3.125);
        for (a, b, sign) in [(&old, &new, 1.), (&new, &old, -1.)] {
            let mut translation = [0.; 3];
            translation[d] = sign * 0.5 * h[d];
            let sweep = ApertureSweep::new(a, b, [0.; 3], translation, 0.).unwrap();
            for normal in Axis::ALL {
                let face = grid.face_index(normal, [3; 3]).unwrap();
                let q = sweep.face(normal, face).unwrap();
                let perpendicular = axis == normal;
                // The step crosses lattice coordinate 3 at t=3/4. A normal
                // face opens instantly. Along a tangential one the open
                // strip grows linearly to width 1/8, a space-time triangle.
                let area = grid.cell_volume() / h[normal.index()];
                let fraction = if perpendicular { 0.25 } else { 1. / 64. };
                let t = if perpendicular { 0.875 } else { 11. / 12. };
                near(q.area_m2 / area, fraction, 1e-14);
                near(q.time_fraction, if sign > 0. { t } else { 1. - t }, 1e-14);
                let mut center = grid.face_position(normal, [3; 3]).unwrap();
                if !perpendicular {
                    center[d] = grid.origin()[d] + (3. + 0.125 / 3.) * h[d];
                }
                for (actual, expected) in q.centroid_m.into_iter().zip(center) {
                    near(actual, expected, 1e-14);
                }
            }
        }
    }
}

fn diamond(grid: &GridGeometry, pivot: Point, half: f64, angle: f64) -> CutCellGeometry {
    let (s, c) = (angle + FRAC_PI_4).sin_cos();
    let vertices = (0..8)
        .map(|i| {
            let x = [-half, half][i & 1];
            let z = [-half, half][(i >> 2) & 1];
            [
                pivot[0] + c * x - s * z,
                [2., 6.][(i >> 1) & 1],
                pivot[2] + s * x + c * z,
            ]
        })
        .collect();
    CutCellGeometry::from_fragmented_prism(grid, &mesh(vertices), LIMIT).unwrap()
}

#[test]
fn a_rotating_corner_briefly_intercepts_a_face_between_fully_open_endpoints() {
    let grid = GridGeometry::new([8; 3], [1.; 3], [0.; 3]).unwrap();
    let pivot = [4., 4., 4.5];
    let radius = 2.0001;
    let a = diamond(&grid, pivot, radius / SQRT_2, -0.4);
    let b = diamond(&grid, pivot, radius / SQRT_2, 0.6);
    let face = grid.face_index(Axis::X, [6, 3, 4]).unwrap();
    for cut in [&a, &b] {
        assert_eq!(cut.open_areas(Axis::X)[face], 1.);
    }
    let sweep = ApertureSweep::new(&a, &b, pivot, [0.; 3], -1.).unwrap();
    assert!(sweep.may_cross(Axis::X, face));
    assert!(!sweep.may_cross(Axis::X, grid.face_index(Axis::X, [7, 3, 4]).unwrap()));
    assert!(!sweep.may_cross(Axis::Y, grid.face_index(Axis::Y, [4, 1, 4]).unwrap()));
    let q = sweep.face(Axis::X, face).unwrap();
    // The diamond crosses x=6 at ±acos(2/r) around t=0.4. Its blocked
    // width is (2 r cos(u) − 4)/cos(2u) there. Neither endpoint nor any
    // Gauss node of the unsplit interval lies in this short opening.
    let u = (2. / radius).acos();
    let blocked = 2. * (SQRT_2 * radius * (SQRT_2 * u.sin()).atanh() - 2. * (2. * u).sin().atanh());
    assert!(blocked > 1e-6);
    near(q.area_m2, 1. - blocked, 1e-14);
    near(q.time_fraction * q.area_m2, 0.5 - 0.4 * blocked, 1e-14);
    near(q.centroid_m[2], 4.5, 1e-14);
    // The event and integration budgets also bound deliberately excessive
    // angular travel, even when the two endpoint geometries match.
    let many = ApertureSweep::new(&a, &a, pivot, [0.; 3], TAU * 1000.).unwrap();
    assert_eq!(many.face(Axis::X, face), Err(Error::RasterizationLimit));
}

#[test]
fn a_rigid_side_can_temporarily_uncover_a_face_closed_at_both_endpoints() {
    let grid = GridGeometry::new([8; 3], [1.; 3], [0.; 3]).unwrap();
    let pivot = [4.; 3];
    let half = SQRT_2 - 1e-4;
    let a = diamond(&grid, pivot, half, -0.4);
    let b = diamond(&grid, pivot, half, 0.6);
    let face = grid.face_index(Axis::X, [5, 3, 4]).unwrap();
    for cut in [&a, &b] {
        assert_eq!(cut.open_areas(Axis::X)[face], 0.);
    }
    let sweep = ApertureSweep::new(&a, &b, pivot, [0.; 3], -1.).unwrap();
    assert!(sweep.may_cross(Axis::X, face));
    let q = sweep.face(Axis::X, face).unwrap();
    // At the corner x=z=5 the rotating side reaches its nearest position
    // at phi = π/4. Integrate the width 1 + cot(phi) − half / sin(phi).
    let primitive = |phi: f64| phi + phi.sin().ln() - half * (0.5 * phi).tan().ln();
    let u = (half / SQRT_2).acos();
    let expected = primitive(FRAC_PI_4 + u) - primitive(FRAC_PI_4 - u);
    assert!(expected > 1e-6);
    near(q.area_m2, expected, 1e-14);
}

struct Motion {
    pivot: Point,
    translation: Point,
    angle: f64,
}

impl Motion {
    fn flux(&self, q: SweptAperture, d: usize) -> f64 {
        let r = |i: usize| q.centroid_m[i] - self.pivot[i] - q.time_fraction * self.translation[i];
        let cross = [r(2), 0., -r(0)];
        q.area_m2 * (self.translation[d] + self.angle * cross[d])
    }

    fn sweep(&self, a: &CutCellGeometry, b: &CutCellGeometry) -> ApertureSweep {
        ApertureSweep::new(a, b, self.pivot, self.translation, self.angle).unwrap()
    }

    // A divergence-free rigid field transports exactly the complement of
    // the moving solid. Its integrated outward flux must equal the old
    // fluid volume minus the new one, cell by cell and part by part.
    fn check_cells(&self, a: &CutCellGeometry, b: &CutCellGeometry) {
        let sweep = self.sweep(a, b);
        let grid = a.geometry();
        let mut flux = vec![0.; grid.cell_len()];
        for axis in Axis::ALL {
            let d = axis.index();
            for face in 0..grid.face_len(axis) {
                let mut p = coordinate(grid.face_counts(axis), face);
                let q = sweep
                    .face(axis, face)
                    .unwrap_or_else(|e| panic!("{axis:?} {p:?}: {e:?}"));
                let volume = self.flux(q, d);
                if let Some(cell) = grid.cell_index(p) {
                    flux[cell] -= volume;
                }
                if p[d] > 0 {
                    p[d] -= 1;
                    flux[grid.cell_index(p).unwrap()] += volume;
                }
            }
        }
        for (cell, v) in flux.into_iter().enumerate() {
            let expected = a.fluid_volumes()[cell] - b.fluid_volumes()[cell];
            near(v, expected, 5e-12 * grid.cell_volume());
        }
    }

    fn check_parts(&self, a: &CutCellGeometry, b: &CutCellGeometry, layout: &FragmentLayout) {
        let sweep = self.sweep(a, b);
        let grid = a.geometry();
        let old = layout.at(a, LIMIT).unwrap();
        let new = layout.at(b, LIMIT).unwrap();
        let mut flux = vec![[0.; 2]; old.cells().len()];
        let mut moments = [0.; 5];
        let weighted = |q: SweptAperture| {
            let [x, y, z] = q.centroid_m;
            [1., x, y, z, q.time_fraction].map(|m| m * q.area_m2)
        };
        for (i, f) in old.faces().iter().enumerate() {
            let q = sweep
                .fragment_face(&old, &new, i)
                .unwrap_or_else(|e| panic!("face {f:?}: {e:?}"));
            // At the sampled paddle cadence there are no intermediate
            // openings across slots closed at both ends of the step.
            if f.area_m2 == 0. && new.faces()[i].area_m2 == 0. {
                assert_eq!(q.area_m2, 0.);
            }
            let volume = self.flux(q, f.axis.index());
            for (owner, sign) in [(f.low, 1.), (f.high, -1.)] {
                if let Ok(j) = old.cells().binary_search_by_key(&owner.cell, |c| c.cell) {
                    flux[j][owner.part] += sign * volume;
                }
            }
            for (sum, value) in moments.iter_mut().zip(weighted(q)) {
                *sum += value;
            }
            if old
                .faces()
                .get(i + 1)
                .is_none_or(|g| (g.face, g.axis) != (f.face, f.axis))
            {
                let full = sweep.face(f.axis, f.face).unwrap();
                let scale = grid.cell_volume() / grid.spacing()[f.axis.index()];
                for (actual, expected) in moments.into_iter().zip(weighted(full)) {
                    near(actual, expected, 5e-12 * scale);
                }
                moments = [0.; 5];
            }
        }
        for (i, f) in old.links().iter().enumerate() {
            let q = sweep.link(&old, &new, i).unwrap();
            if f.area_m2 == 0. && new.links()[i].area_m2 == 0. {
                assert_eq!(q.area_m2, 0.);
            }
            assert_eq!(f.parts, [0, 1]);
            let volume = self.flux(q, f.axis.index());
            let v = [flux[i][0] + volume, flux[i][1] - volume];
            for (part, v) in v.into_iter().enumerate() {
                let expected = old.cells()[i].volume_m3[part] - new.cells()[i].volume_m3[part];
                near(v, expected, 5e-12 * grid.cell_volume());
            }
        }
    }
}

#[test]
fn simultaneous_translation_and_rotation_transport_rigid_volume_on_a_stretched_grid() {
    let grid = GridGeometry::new([8; 3], [0.25, 0.125, 0.5], [-1., -2., 3.]).unwrap();
    let initial = box_prism(&grid, [2.3, 2.25, 2.1], [5.5, 5.625, 5.3]);
    let m = Motion {
        pivot: [-0.15, 1., 4.7],
        translation: [0.12, 0.06, -0.17],
        angle: 0.12,
    };
    let (s, c) = m.angle.sin_cos();
    let finish = mesh(
        initial
            .vertices()
            .iter()
            .map(|&[x, y, z]| {
                let rx = x - m.pivot[0];
                let rz = z - m.pivot[2];
                [
                    m.pivot[0] + m.translation[0] + c * rx + s * rz,
                    y + m.translation[1],
                    m.pivot[2] + m.translation[2] + c * rz - s * rx,
                ]
            })
            .collect(),
    );
    let a = CutCellGeometry::from_fragmented_prism(&grid, &initial, LIMIT).unwrap();
    let b = CutCellGeometry::from_fragmented_prism(&grid, &finish, LIMIT).unwrap();
    m.check_cells(&a, &b);
}

fn paddle_motion(degrees: f64, frame: f64, step: f64) -> Motion {
    let theta = |t: f64| 0.5 * degrees.to_radians() * (1. - (TAU * (t / 240.)).cos());
    Motion {
        pivot: [0.4, 0., 0.4],
        translation: [0.; 3],
        angle: theta(frame) - theta(frame + step),
    }
}

pub(super) fn check_interval(
    degrees: f64,
    frame: f64,
    step: f64,
    a: &CutCellGeometry,
    b: &CutCellGeometry,
    layout: &FragmentLayout,
) {
    if a.has_split_cells() || b.has_split_cells() {
        paddle_motion(degrees, frame, step).check_parts(a, b, layout);
    }
}

#[test]
fn rotating_paddle_conserves_volume_in_each_opening_closing_and_split_control() {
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
        let motion = paddle_motion(swing, t as f64, 1.);
        motion.check_cells(&a, &b);
        motion.check_parts(&a, &b, &layout);
    }
}

#[test]
fn an_endpoint_aligned_with_a_side_stays_exactly_blocked_as_the_paddle_stops() {
    let a = pose(80, 90., 119);
    let b = pose(80, 90., 120);
    let f = a.geometry().face_index(Axis::X, [34, 3, 36]).unwrap();
    for cut in [&a, &b] {
        assert_eq!(cut.open_areas(Axis::X)[f], 0.);
    }
    for (first, last, t, step) in [(&a, &b, 119., 1.), (&b, &a, 120., -1.)] {
        let sweep = paddle_motion(90., t, step).sweep(first, last);
        assert_eq!(sweep.face(Axis::X, f).unwrap().area_m2, 0.);
    }
}

#[test]
fn stationary_sweep_matches_every_fragment_and_rejects_inconsistent_inputs() {
    let a = pose(60, 90., 20);
    let b = pose(60, 90., 21);
    let other = pose(30, 90., 20);
    let layout = FragmentLayout::new(&[&a, &b], LIMIT).unwrap();
    let old = layout.at(&a, LIMIT).unwrap();
    let wrong = layout.at(&b, LIMIT).unwrap();
    let still = ApertureSweep::new(&a, &a, [0.; 3], [0.; 3], 0.).unwrap();
    let check = |q: SweptAperture, area: f64, centroid: Point| {
        near(q.area_m2, area, 1e-18);
        assert_eq!(q.time_fraction, 0.5);
        if area > 0. {
            for (x, y) in q.centroid_m.into_iter().zip(centroid) {
                near(x, y, 1e-14);
            }
        }
    };
    for (i, f) in old.faces().iter().enumerate() {
        check(
            still.fragment_face(&old, &old, i).unwrap(),
            f.area_m2,
            f.centroid_m,
        );
    }
    for (i, f) in old.links().iter().enumerate() {
        check(still.link(&old, &old, i).unwrap(), f.area_m2, f.centroid_m);
    }
    assert!(still.fragment_face(&old, &wrong, 0).is_err());
    assert!(still.link(&wrong, &old, 0).is_err());
    assert!(still.face(Axis::Z, usize::MAX).is_err());
    assert!(ApertureSweep::new(&a, &b, [0.; 3], [0.; 3], 0.).is_err());
    assert!(ApertureSweep::new(&a, &other, [0.; 3], [0.; 3], 0.).is_err());
    assert!(ApertureSweep::new(&a, &a, [0.; 3], [0.; 3], f64::NAN).is_err());
    assert!(ApertureSweep::new(&a, &a, [f64::INFINITY; 3], [0.; 3], 0.).is_err());
}
