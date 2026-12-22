//! Multiple independently moving shells, with a common projection onto
//! the XY plane. Each pose uses its original mesh and winding.
use super::*;

fn path(base: usize, delta: Point, angle: f64) -> BodyMotion {
    BodyMotion {
        pivot_m: world([4., 4., base as f64 + 4.]),
        rotation_rad: [0., 0., angle],
        ..motion(delta)
    }
}

fn pose_at(paths: &[BodyMotion], t: f64) -> CutCellGeometry {
    let grid = GridGeometry::new([8, 8, 6 * paths.len() as u64 + 2], H, O).unwrap();
    let ring = square(2.25, 5.75);
    let center = world([4.; 3]);
    let meshes = paths
        .iter()
        .enumerate()
        .map(|(i, body)| {
            let (s, c) = (t * body.rotation_rad[2]).sin_cos();
            rings(
                &ring,
                &ring,
                |p| {
                    let [x, y, z]: Point = array::from_fn(|j| p[j] - center[j]);
                    let rotated = [x * c - y * s, x * s + y * c, z];
                    array::from_fn(|j| rotated[j] + body.pivot_m[j] + t * body.displacement_m[j])
                },
                i % 2 == 1,
            )
        })
        .collect::<Vec<_>>();
    CutCellGeometry::from_closed_bodies(&grid, &meshes.iter().collect::<Vec<_>>(), LIMIT).unwrap()
}

#[test]
fn every_slot_in_a_column_distinguishes_fixed_and_moving_walls() {
    // Deliberately reverse constructor order relative to the sample ray.
    let dz = |k: usize| [0., 0.5, -0.5][k % 3];
    let paths: [BodyMotion; MAX_CUT_BODIES] = array::from_fn(|i| {
        let k = MAX_CUT_BODIES - 1 - i;
        path(6 * k, [0., 0., dz(k)], 0.)
    });
    let old = pose_at(&paths, 0.);
    let next = pose_at(&paths, 1.);
    let mut sweep = PatchSweep::from_bodies(&old, &next, &paths, || false).unwrap();
    for k in 0..MAX_CUT_BODIES {
        let base = 6 * k;
        let mut read = |x, z, at| {
            sweep
                .patch(
                    window(
                        Axis::Z,
                        [x, 3, base + z],
                        at,
                        [0.125, 0.25, 0.],
                        [0.875, 0.75, 1.],
                    ),
                    || false,
                )
                .unwrap()
        };
        // The farther bodies along the same ray contribute nothing in
        // the gap. An aperture in the middle of each body is blocked.
        let gap = read(3, 1, 0.);
        close(gap.area_m2 / (H[0] * H[1]), 0.375);
        assert_eq!(gap.time_fraction, 0.5);
        assert_eq!(read(3, 4, 0.).area_m2, 0.);
        if dz(k) == 0. {
            // Only [2.125,2.25] of the X interval remains open.
            check(
                read(2, 4, 0.5),
                Axis::Z,
                base as f64 + 4.5,
                [0.0625, 0.0625 * 2.1875, 0.0625 * 3.5, 0.03125],
            );
        } else {
            // Either cap uncovers the rectangle at exactly half time.
            let z = if dz(k) > 0. { 2 } else { 5 };
            check(
                read(3, z, 0.5),
                Axis::Z,
                (base + z) as f64 + 0.5,
                [0.1875, 0.1875 * 3.5, 0.1875 * 3.5, 0.1875 * 0.75],
            );
        }
    }
}

#[test]
fn only_the_body_at_the_outlet_controls_its_phase_cut() {
    use crate::cut_cell::swept::AperturePlane;
    let paths = [path(6, ZERO, 0.), path(0, [0., 0., 0.5], 0.)];
    let old = pose_at(&paths, 0.);
    let next = pose_at(&paths, 1.);
    let mut sweep = PatchSweep::from_bodies(&old, &next, &paths, || false).unwrap();
    for (z, selected, wet) in [(2, 7. / 32., 0.5), (8, 0., 0.)] {
        let patch = window(Axis::Z, [3, 3, z], 0.5, ZERO, FULL);
        let plane = AperturePlane {
            n: [1., 0., 0.],
            k: 0.25,
            travel: [0.25, 0., 0.],
            at: 0.5,
        };
        // Only the moving cap uncovers its link, at t=1/2. From that
        // instant the selected strip has width (1+t)/4.
        let result = sweep.phase(patch, plane, || false).unwrap();
        close(result[0] / (H[0] * H[1]), selected);
        close(result[1] / (H[0] * H[1]), wet);
    }
}

#[test]
fn opposite_rotations_share_the_column_with_a_stationary_body() {
    let paths = [
        path(6, ZERO, 0.),
        path(12, [0.04, -0.01, -0.03], -0.037),
        path(0, [-0.02, 0.04, 0.03], 0.055),
    ];
    let old = pose_at(&paths, 0.);
    let next = pose_at(&paths, 1.);
    let mut sweep = PatchSweep::from_bodies(&old, &next, &paths, || false).unwrap();
    for (body, z) in paths.iter().zip([9, 15, 3]) {
        let measured = sweep
            .patch(
                window(Axis::Z, [5, 4, z], 0.5, [0.25, 0.125, 0.], [1., 0.875, 1.]),
                || false,
            )
            .unwrap();
        // Inverse rotation gives the exact X coordinate of the right
        // wall at each y. The query never reaches the top/bottom faces.
        let section = |t: f64| {
            let (s, c) = (t * body.rotation_rad[2]).sin_cos();
            let [dx, dy, _] = body.displacement_m;
            cubic(0.125, 0.875, |y| {
                let x = 4. + (t * dx + (1.75 * H[0] - (H[1] * y - t * dy) * s) / c) / H[0];
                assert!(x > 5.25 && x < 6.);
                let width = 6. - x;
                [width, width * 0.5 * (x + 6.), width * (4. + y), t * width]
            })
        };
        let mut expected = [0.; 4];
        for i in 0..64 {
            let step = cubic(i as f64 / 64., (i + 1) as f64 / 64., section);
            for (value, add) in expected.iter_mut().zip(step) {
                *value += add;
            }
        }
        check(measured, Axis::Z, z as f64 + 0.5, expected);
    }
}

#[test]
fn reject_inconsistent_motion_and_moving_shells_that_exchange_positions() {
    let swap = [path(0, [0., 0., 6.], 0.), path(6, [0., 0., -6.], 0.)];
    let old = pose_at(&swap, 0.);
    let next = pose_at(&swap, 1.);
    let check =
        |motion: &[BodyMotion]| PatchSweep::from_bodies(&old, &next, motion, || false).err();
    assert_eq!(
        check(&swap),
        Some(Error::MovingGeometry(Invalid::BodyClearance))
    );
    assert_eq!(
        check(&swap[..1]),
        Some(Error::MovingGeometry(Invalid::InvalidShell))
    );
    let mut bad = swap;
    bad[1].rotation_rad[1] = f64::NAN;
    assert_eq!(
        check(&bad),
        Some(Error::MovingGeometry(Invalid::InsufficientPrecision))
    );
    assert_eq!(
        check(&[BodyMotion::default(); MAX_CUT_BODIES + 1]),
        Some(Error::MovingGeometry(Invalid::RasterizationLimit))
    );
}
