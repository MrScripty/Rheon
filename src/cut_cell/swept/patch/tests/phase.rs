use super::*;
use crate::cut_cell::swept::AperturePlane;

fn check_phase(
    sweep: &mut PatchSweep<'_>,
    patch: &Patch,
    plane: AperturePlane,
    expected: [f64; 2],
) {
    let d = patch.axis.index();
    let unit = H[(d + 1) % 3] * H[(d + 2) % 3];
    let query = || window(patch.axis, patch.p, patch.at, patch.lo, patch.hi);
    let measured = sweep.phase(query(), plane, || false).unwrap();
    let wet = sweep.patch(query(), || false).unwrap();
    close(measured[1] / unit, wet.area_m2 / unit);
    for (got, want) in measured.into_iter().zip(expected) {
        close(got / unit, want);
    }
}

#[test]
fn liquid_cannot_enter_a_gap_that_opens_ahead_of_it() {
    let (old, new, path) = swept_prism(&square(2.25, 5.75), false, [0., 0.125, 0.]);
    let mut sweep = PatchSweep::new(&old, &new, path, || false).unwrap();
    let patch = window(Axis::X, [4, 5, 3], 0., [0., 0.5, 0.], FULL);
    // The wet strip starts at y=3/4+t/8. Interpolating the endpoint
    // masks would leak a strip of average width 1/48 at equal speed.
    for speed in [0., 0.0625, 0.125, 0.1875] {
        let plane = AperturePlane {
            n: [0., 1., 0.],
            k: 0.75,
            travel: [0., speed, 0.],
            at: 1.,
        };
        let width = 0.5 * (speed - 0.125).max(0.);
        check_phase(&mut sweep, &patch, plane, [width, 0.1875]);
        let gas = AperturePlane {
            n: [0., -1., 0.],
            k: -0.75,
            ..plane
        };
        check_phase(&mut sweep, &patch, gas, [0.1875 - width, 0.1875]);
    }
    // A fast front only catches the wet edge in the last 1/256 step.
    let late = AperturePlane {
        n: [0., 1., 0.],
        k: 0.625 + 0.125 / 256.,
        travel: [0., 0.25, 0.],
        at: 0.,
    };
    check_phase(&mut sweep, &patch, late, [0.0625 / 256_f64.powi(2), 0.1875]);
}

#[test]
fn face_normal_arrival_uses_the_wet_area_after_arrival() {
    let (old, new, path) = swept_prism(&square(2.25, 5.75), false, [0., -0.25, 0.]);
    let mut sweep = PatchSweep::new(&old, &new, path, || false).unwrap();
    let patch = window(Axis::X, [4, 5, 3], 0., [0., 0.5, 0.], [1., 0.75, 1.]);
    // Aperture t/4 and liquid present for t≥1/2. The normal coordinate
    // at this MAC face is one in the donor, despite patch.at == 0.
    let plane = AperturePlane {
        n: [1., 0., 0.],
        k: 0.75,
        travel: [0.5, 0., 0.],
        at: 1.,
    };
    check_phase(&mut sweep, &patch, plane, [3. / 32., 1. / 8.]);
    let backwards = AperturePlane {
        k: 1.25,
        travel: [-0.5, 0., 0.],
        ..plane
    };
    check_phase(&mut sweep, &patch, backwards, [1. / 32., 1. / 8.]);
}

#[test]
fn a_moving_front_cuts_a_translating_diagonal_wedge_on_an_internal_link() {
    let ring = [
        [2.75, 2.25],
        [5.25, 2.25],
        [5.75, 2.75],
        [5.75, 5.25],
        [5.25, 5.75],
        [2.75, 5.75],
        [2.25, 5.25],
        [2.25, 2.75],
    ];
    let delta = [0.0625, 0.0625, 0.];
    let (old, new, path) = swept_prism(&ring, true, delta);
    let patch = window(Axis::Z, [5, 5, 4], 0.75, [0.125; 3], [0.625; 3]);
    // The open right triangle has leg 1/4−t/8. Its part to the left
    // of x=1/4+3t/8 is another right triangle with leg (t/4−1/8)₊.
    let plane = AperturePlane {
        n: [1., 0., 1.],
        k: 1.,
        travel: [0.125, 0., 0.25],
        at: 0.75,
    };
    let mut sweep = PatchSweep::new(&old, &new, path, || false).unwrap();
    let mut reverse = PatchSweep::new(&new, &old, motion(delta.map(|x| -x)), || false).unwrap();
    let expected = [1. / 768., 7. / 384.];
    check_phase(&mut sweep, &patch, plane, expected);
    let backwards = AperturePlane {
        k: 1.375,
        travel: plane.travel.map(|x| -x),
        ..plane
    };
    check_phase(&mut reverse, &patch, backwards, expected);
}

#[test]
fn a_reentrant_notch_retains_the_selected_triangle_between_its_walls() {
    let bracket = [
        [2.25, 2.25],
        [5.75, 2.25],
        [5.75, 3.5],
        [4.5, 3.5],
        [4.5, 5.75],
        [2.25, 5.75],
    ];
    let (old, new, path) = swept_prism(&bracket, false, [0.125, -0.125, 0.]);
    let mut sweep = PatchSweep::new(&old, &new, path, || false).unwrap();
    let patch = window(Axis::Z, [4, 3, 3], 0.75, [0.125; 3], [0.875; 3]);
    let plane = AperturePlane {
        n: [1., 1., 0.],
        k: 1.125,
        travel: [0., 0., 0.],
        at: 0.75,
    };
    // The wet rectangle has sides (3−t)/8 and (3+t)/8. The moving
    // notch corner follows x+y=1, leaving a triangle of leg 1/8.
    check_phase(&mut sweep, &patch, plane, [1. / 128., 13. / 96.]);
}

#[test]
fn phase_queries_share_work_limits_and_reject_invalid_planes() {
    let (old, new, path) = swept_prism(&square(2.25, 5.75), false, [0., 0.125, 0.]);
    let mut sweep = PatchSweep::new(&old, &new, path, || false).unwrap();
    let patch = || window(Axis::X, [4, 5, 3], 0., [0., 0.5, 0.], FULL);
    let plane = AperturePlane {
        n: [0., 1., 0.],
        k: 0.75,
        travel: [0., 0.125, 0.],
        at: 1.,
    };
    for invalid in [
        AperturePlane {
            n: [f64::NAN; 3],
            ..plane
        },
        AperturePlane {
            travel: [f64::INFINITY; 3],
            ..plane
        },
        AperturePlane {
            k: f64::NAN,
            ..plane
        },
        AperturePlane { at: -1., ..plane },
    ] {
        assert_eq!(
            sweep.phase(patch(), invalid, || false),
            Err(Error::MovingGeometry(Invalid::InsufficientPrecision))
        );
    }
    let mut polls = 0;
    assert_eq!(
        sweep.phase(patch(), plane, || {
            polls += 1;
            polls == 2
        }),
        Err(Error::Cancelled)
    );
    sweep.remaining = 1;
    assert_eq!(
        sweep.phase(patch(), plane, || false),
        Err(Error::MovingGeometry(Invalid::RasterizationLimit))
    );
    assert_eq!(sweep.remaining, 0);
}
